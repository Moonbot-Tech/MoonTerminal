# From an event to the next visible frame

[Decision map](../DECISIONS.md) · [Which session is live?](cores.md#readiness) · [Cancel](#feed) · [Report pressure](#can-a-history-change-leave-a-live-entry-on-the-exchange) · [A quiet market](#what-wakes-a-quiet-core) · [Missing order](#rows) · [Rendering cost](#is-the-panel-doing-the-work) · [Stale profit](#publication) · [Downloads](#when-a-deal-window-competes-with-a-download) · [Save and quit](#shutdown)

**“I pressed Cancel. For a second the bid was still there.”** First match the worker, side, actual fills and remaining exchange quantity. Until the exchange removes the bid it can still buy. A line remaining on screen can also be the last frame of a bid that has already gone.

| Last fact established | What could still be waiting? | Independent observation |
|---|---|---|
| Click accepted | Local feed queue, settings for an entry, SDK, core, exchange | [Which commands reach the core](#feed). A second press on a market can find a different order. |
| Order removed at the core | Event, captured row, publication, consumer | [What survives a stall](#which-orders-survive-a-stall). Look for the same UID's final status and filled quantity. |
| Line history has the end | Row replacement, overlay invalidation or a frame | [Line vs table](#rows) and [presented revision](#which-changes-deserve-a-frame). |
| Account or Report still shows the old value | A repair request, database commit, conversion or a new read | [Which balance was refreshed](cores.md#one-wallet-two-connections) and [which report revision arrived](#publication). |

## Feed

One connection has a loop serving SDK events and local commands. `recv_fresh` tests the **current Ready interval** at dequeue. Say a bid was live at 12:00:00 and Cancel entered the queue then. At 12:00:14 it can still go through. At 12:00:16 it is too old. The comparison is strictly over 15 seconds. If the feed recorded a new Ready interval at 12:00:03, even dequeue at 12:00:04 rejects that old click. An accepted request already handed on cannot be recalled by this test.

| Two similar requests | Why one can wait and the other cannot |
|---|---|
| Tick a strategy vs tick and Start | Checks describe desired state. A stale combined request can keep the checks alone. A future [Start checked](strategies.md#checked-running-and-allowed-to-trade) can therefore start a strategy whose original Start never ran. |
| [Refresh working buys](strategies.md#the-order-already-on-the-book) from the editor vs an agent | After 16 seconds in the queue a desktop strategy edit can still displace a newer entry. The agent's edit expires like Cancel Buy, even with time left on the [approval](channels.md#what-did-approval-authorize). |
| Permanent vs temporary blacklist | A list edit can arrive late. A temporary ban measured from delivery would expire later than requested, so it passes the live-action test. Click immunity is time-sensitive too. Applying it late changes the next [group move](exits.md#moving-a-price-or-a-group). |
| Refresh a service page vs change its observer | A refresh can ask the current session. A tracked WatchDog or outgoing Telegram action belongs to the old one. A drop can end a waiting UI operation here, before any [core receipt](channels.md#ownership). |
| Change chart subscriptions vs place two orders | Each market role replaces the complete demand. The newest can stand for earlier ones. Each click still needs its own [price, exit settings and sequence](orders.md#dispatch). |

`drain_commands` yields to events after 256 admitted commands. Discarding stale actions inside the receive loop can consume more queue entries. Empty and budget-exhausted turns both adopt the latest market role, drive the compact client settings and let ordinary full writes proceed when that sequence is idle. An [agent settings write](cores.md#whose-edit-reaches-the-core) already sent can still receive its answer. Only the empty path here tries due chart text outside an agent probe and permits sleep. Closing the command channel ends this loop.

[**A new order waits, a cancellation overtakes it.**](orders.md#why-a-later-cancel-can-run-first) Compact edits can combine up to an order. Moving two different sets of exits ahead of two buys changes the first buy. This feed waits before sending an ordinary full write. [Another client](cores.md#whose-edit-reaches-the-core) can still restore an older value. Meanwhile Cancel and an edit to an existing stop can reach the SDK directly.

**Where was OK when the core restarted?** The feed drains its inbox before processing connection events. A restart clears the [two settings writers](cores.md#whose-edit-reaches-the-core). A settings OK still in the inbox can enter a writer on the next pass. `recv_fresh` checks the Ready interval for a manual Buy or a temporary ban, but passes that settings edit through.

### Can a history change leave a live entry on the exchange?

A report page and Cancel share **the same feed thread**. The writer runs separately. If the feed waited for space to deliver a page, a queued Cancel could expire while the bid remained executable. The queue holds 16,384 messages. A page and a single live update each take one slot.

`ReportSink::send` tries once without waiting. Skipping just the missed page and accepting the next would let an acknowledgement move [the restart point](reports.md#recovery) past a hole. The first refusal closes the shared sender across cores. The accepted prefix can still commit and acknowledge. Cancel can proceed. Reporting can now be stale on **another** core even after the queue drains. Compare the last accepted page, the first refusal, a later acknowledgement of that accepted page and the next launch.

The [move wizard](cores.md#move-with-history) uses `flush` on a worker. A full queue can refuse this request **without closing the sender**. The wizard cannot certify the copy. A successful reply covers accepted work ahead of the request. It cannot produce an unseen close or a page still in flight from the core.

### When history is readable but recording is off

At startup a reader can see old trades during the full integrity check. The writer cannot yet tell a feed where to resume. `writer_pending` leaves a wake and keeps the core operating. Requesting the report schema would turn on live delivery, so the feed waits to declare catch-up. Once the writer starts, an epoch and cursor, a legacy cursor or a fresh download decide what to request. A writer parked after an inconclusive check can leave old history readable until the trader [starts a fresh replica](reports.md#recovery).

**Even a core with reports off can be affected.** The same writer stores measured clock corrections. While its start is pending, the feed holds back new offsets on those cores too. A chart, an [entry notice](channels.md#which-event-starts-the-clock) and Report can all depend on [how a core-local time becomes UTC](reports.md#time). Finishing initialization and remaining able to record are different checks. A later full queue takes the separate path above.

## Wake and fan-out

### What wakes a quiet core?

A command or SDK event wakes the feed. Work already owed can become due in silence. The loop sleeps to the earliest deadline, including startup progress, a deferred strategy-edit publication, account repair, key checks, trace pacing, market probes, clock sampling and restart identity. A confirmed edit held by its 250 ms publication limit still needs a wake even with no new market event. Conversely, a due table waiting for the consumer omits that deadline until collection wakes the producer. Leaving an expired deadline active there would spin.

The desktop has two routes into the same foreground thread.

* **Event.** Producers share `FeedWakeTx`. Consume queued tokens and clear the signal **before** `SessionManager::drain` so an arrival during the pass can request another. The manager drains in [configuration order](cores.md#identity). A busy A can delay B. Telegram and AI calls run even on a wake carrying no feed messages. A price-only wake can notify market observers without rebuilding the shell.
* **Elapsed time.** The 100 ms coordinator advances pending stops, sounds, warning samples, reconnections, core updates, reports and saves. The timer runs in the background. Resuming the work still needs the foreground thread. If drawing stalls, a feed can process a queued Cancel while the desktop's [stop after fill](exits.md#matching-a-later-stop-to-one-order) waits.

Station clears its feed wake before draining too. It remaps providers after identity changes, processes reconnects, bot and agent work and checks for another retained wake before parking. A bot request can reach this loop with every desktop window closed. If draining slows, compare the age of the [phone's order list](channels.md#who-can-reuse-an-orders-answer) with the market stream and with the core's own order log.

**A ping can matter without a new reading on screen.** Ordinary telemetry feeds the [warning sampler](cores.md#warnings). A Compact change also affects badges. A ping that resolves a pending switch can put the first failure message in an empty queue. That transition needs to wake the active shell even in a quiet market. Conversely, identical Problems and folder snapshots need no redraw. An unchanged [Telegram snapshot](channels.md#ownership) can still end the editor's wait.

## Rows

**Line visible, row missing.** On desktop, line updates normally cool down for 50 ms and tables for 250 ms. `CoalescedDeadline` lets a first line through immediately. The table starts with its first cooldown running. A burst does not push a queued deadline out with every event. The next cooldown starts after construction, at publication. A trace point alone schedules lines on desktop and a table on Station. When both are due the table covers both.

A flagged command can request a table immediately. It may reflect a locally changed retained order or precede an asynchronous creation. A client settings snapshot also rebuilds orders. A position with an unfixed stop can acquire a different [displayed SL](exits.md#before-the-first-fill) while no order event arrived. An early table, even an empty one, can precede `OrdersConfirmed`. The [move wizard](cores.md#move-with-history) requires the order subscription, Ready and that confirmation before relying on the list.

`CoreData::apply_with_retirement` ingests earlier partial turns, then the complete rows and finals for **both** publications. Only `Orders` replaces the table and UID index and advances the table revision. A line can therefore precede the row needed for [Cancel](exits.md#phase). A line can also identify a candidate for Now or AtFill. Carry needs the filled row when matching. AtFill needs it later to compute the price. Disabling order delivery can leave the [individual stop](exits.md#matching-a-later-stop-to-one-order) without a target.

### Which orders survive a stall?

1. **Before construction.** A live core admits one outstanding line or table batch. `FeedRx::try_recv` releases the slot when it takes the message, before applying or drawing it. A synthetic startup can queue two batches. Other message kinds do not share this bound. While held back the producer keeps the work due and captures order events.
2. **Before the snapshot.** `PendingTurns` first folds above 512 rows, counting an empty turn as one. It keeps the latest row per UID across earlier turns in the order of those last appearances. The last turn stays separate because only that turn overlays the current snapshot.

   Suppose an update at 101 is followed by a snapshot-only resync to 102. Dropping the empty final turn can lay 101 back over 102. Intermediate reprices can disappear. A captured final can survive removal from the snapshot. Final evidence for [tracking an agent order](channels.md#which-order-did-it-create) travels separately.

3. **After application.** Replaced rows and their traces go to a shared disposal worker. At 64 queued batches a manager can retain one further batch and stop draining **all** sessions. On its next pass it retries that batch first. The worker wakes the waiting drain after releasing allocations. A failed enqueue itself gives no such progress. Under pressure, check both the next batch on A and the first message on B.

### Why did a fill sound before the row changed?

On desktop the feed scans order events for trade sounds before batching rows. A first snapshot already showing a position can seed silently and still allow recognition of its later close. Compare an unfilled baseline followed by a partial execution. A new status or identity invalidates queued sounds for that core. Playback policy and quiet hours are later decisions. A desktop with both orders and reports can also record [observed exit fills](reports.md#picture) from events before a snapshot collapses several fills into one remainder.

A market print can advance the price while none of this happens. Conversely, a fill can sound with the chart hidden. A [phone opening notice](channels.md#which-event-starts-the-clock) starts from a report update and needs its own strategy flag and time window.

### Why did an ETH bid sound when BTC changed?

`play_price_alert_sounds` checks proximity to orders when the core's **order table or lines** change. ETH can repaint on a price tick alone. A BTC order update can then reveal how close ETH came, provided it is still near.

The first reading is silent and needs [prices](market.md#which-price-is-last) for **all** unfinished rows. A missing BTC price can delay the baseline for ETH. Two cores crossing in one drain share at most one beep. Both remember crossing even in quiet mode.

### Which changes deserve a frame?

**An unchanged order moves to the top.** Orders highlights the first row in base order for each (core, market) pair on [Main's open list](workspace.md#how-many-main-charts-can-take-a-command). With two orders on A and one on B sharing a ticker, open only A. Lifting highlighted rows moves one. AllTicker can lift all three. A user-selected header sort wins over both. Changing only a core label, correcting a price without changing order or restoring a different sort each needs the right visible rows on the next frame.

A visible chart checks source revisions and view state, including pending history and calculations. A hidden chart can skip the read. A line change can reach visible charts directly while general backend notices coalesce over 250 ms. Orders additionally checks its own scope and filters. Increasing the general notification rate to fix a missing line can cost every visible panel and still leave a missing table batch.

**Hidden book, busy provider.** A candle request can keep a market active and bring up its book upstream. Sending depth to a client needs separate demand. Compare opening a tick chart directly with [switching from candles to ticks](market.md#who-still-wants-the-market).

**Which revision did we see?** For cancel latency start with a visible Main chart already showing that BUY on an isolated feed. The [cancel probe](orders.md#which-order-appeared) sends a real cancellation of an existing order. Suppressing layout saves does not isolate trading. Compare the line history's `closed_rev` with the revision of **that history** in the presented frame. A clock adjustment can invalidate the UI through `CoreData.order_lines_rev`. Several turns in one publication can advance `order_lines.rev` several times. The two sequences cannot time one another.

An exact revision match identifies the sampled line update. If polling catches a later frame, its time is only an upper bound. A bound above the limit alone leaves latency inconclusive.

### Is the panel doing the work?

For a repaint complaint follow three different paths in the counters. Observe the same interval and windows throughout.

| Observation | Follow next |
|---|---|
| Few `orders_obs_notify`, many `orders_render` | The observer accounts for its own requests. Render also runs when an ancestor rebuilds. Compare `shell_render` before tightening the panel's own limit. |
| Many `chart_frame`, few `chart_present` | Distinguish idle and non-presentable frames. A call to frame need not produce a draw. |
| Many presentations with unchanged prices | Compare camera motion, cursor, book, [overlay and cache](market.md#canvas) work. A presentation can reuse the expensive part. Compare time per actual draw as well as frequency. |

**Only A is on screen. Why does B work harder?** Rendering Assets sets one process-wide timestamp. For three seconds, account feeds can republish valuations on incoming events as often as once a second instead of once in five. A Balance event bypasses that interval. No event, no timed refresh. Even the [phone](channels.md#who-supplies-this-market) can read B's newer valuation if this PC hosts it. A separate Station never sees the PC's timestamp.

A book event names a market. A trade event without a market can wake the entire wanted set, or none with no current demand. Check demand and the panel's own input revision before increasing polling.

Trace `orders_obs_fire → orders_obs_notify → orders_render` and `chart_frame → chart_frame_request → chart_present` in `logs/render_diag.log`. Compare rates over the same interval. Summed microseconds are also per second. In D3D11 compare `base_bake` when moving the camera and moving the cursor over an unchanged base. Shell FPS does not measure chart work. A missing `chart_mouse_move_entity` or `chart_input_notify` sample says nothing about zero input cost.

Use `render` and `ui_stall` separately in `cfg/diagnostics.toml`. Compare lateness (`sched_late_us`) with work (`coord_tick_us`), worst wait from dirtiness to draw (`dirtymax`) with time drawing (`drawmax`). Match the window in stall spans. Adding nested times counts work twice. On station use `main loop pass took` to separate draining, bot work and backlog.

For missing log lines check the target at creation and on reload. Tape cleanup uses `moon_market_record`, manual actions use `moon_app`. When restoring a combined view, apply the limit to the newest events across all cores. Filling it from the first busy core can hide a later event on another.

## Publication

### The same fill arrives live and in a page

A limit order files record 82 with the coin and strategy. A later update supplies just its entry time. A close can omit both the coin and entry time. `CaptureTracker` combines the parts by record number. Even the reverse arrival of the first two updates can complete an opening. A catch-up page can supply the missing fields for a **later live** fill or close. Reading that page alone announces no new opening. A later profit correction carrying the close can hit the recent-close memory and spare a second capture.

This happens **before** handing the update to the report database. One fill can lead to different answers.

* An opening can start recording tape and list prices and produce a [Telegram event](channels.md#which-event-starts-the-clock). The page that restored an already open trade can show it in Report without that notice.
* A close can end recording and on desktop request a copy of the surrounding prints for replay. `capture_closed_trade` needs the market, provider address and a usable time interval. Without them a valid closed trade can still lack [its picture](reports.md#picture). Conversely, a capture request can leave before a refused report write.
* A subsequent [close card](channels.md#why-a-card-can-be-absent) reads committed rows. A line on the chart or even a working tape does not establish that the row became available to this sender.

### The row committed but the total did not change

| Milestone | What else can still be waiting? |
|---|---|
| [Page committed](reports.md#recovery) | Acknowledgement, next page, valuation and observer publication. The writer's 512-message batch can hold far more trades. |
| `ReportRevisionGate` saw the commit | Both kinds of report commit wake valuation. Catch-up, valuation and valuation health can wait for the 60-second publication interval. A live commit, recovery notice or exit-archive change can bring all pending revisions forward. A core refusing Hide can wake a standalone Report window even without a commit. |
| Panel requested a read | Reader admission is separate from writer health. [Slot exhaustion](reports.md#which-store-failed) can delay a healthy database. [Agent tools](channels.md#which-state-was-read) have their own budget as well. |
| Data returned | Report and Analytics have different schedules. Check the filter and generation still allowed to land. A newer filter must survive a slow answer for the previous one. A continuous stream of commits must not give a blocked read unlimited retries. |
| The panel refreshed | Automatic Report reads coalesce over five seconds. Open Yesterday, minimise overnight and restore with zero new trades. The dates still moved. A [rate change](reports.md#money) or a close below the frontier can also change the total without advancing the last record. |

## When a deal window competes with a download

* Replay requests have separate queues by server and purpose but share the server's rate budget. A deal window can wait for the next slot without waiting for the entire tuner run. Local reads are separate. A window can also **add prints** to the [sample](research.md#coverage) the tuner will read.
* A backtest download belongs to the application. Closing the window leaves it running. Relaunch can restore unfinished work paused. The 250 ms check observes the task snapshot, a changed revision wakes observers and the status bar reads text when drawn. Automatic deal replay backfill (usually 30 days) waits for initial cleanup. With Station unavailable, [a deal window can still get data](research.md#coverage) that automatic backfill cannot.
* An open trade can cause recording without a chart. List prices have a separate recorder. A light station can have tape without those prices. Compare **last observation** and **time covered** separately when a live chart and a [saved deal picture](reports.md#picture) favour different sources.

**A print on station only.** The desktop already copied the close. At 12:00:12 a print stamped 12:00:05 arrives. With aligned clocks and a running recorder, station may have sealed only through 12:00:02 because it allows ten seconds for late data. That print still fits. At or behind the written frontier it would be late. A busy BTC stream can advance the frontier for quiet ETH on the same provider. Check the quiet-market and overwritten-ring cases.

Queued candle writes can delay background reads while the frame only polls readiness. On station an unanswered coverage query leaves a market waiting. An answered empty range permits a search for data. Another available reader of that market can make a stalled continuation runnable.

### Can an offline core keep the disk full?

**On Station**, `require_listings` counts each of Station's own sessions even with automatic downloads off. Each must list the trades that could protect shared tape. Listing needs Ready, no outstanding report sync, a provider catalogue, quote and replay address.

* A disconnected core still owes a list if it has not finished one for this generation. After ten minutes with any list missing, the retention pass preserves tape on **every market**. An unknown trade could require any of them.
* A core disabled in Station's configuration has no session. After a fresh start its old intervals can lose that protection. Disabling a group on the PC leaves the Station roster intact. [Desktop cleanup](research.md#which-tapes-survive-cleanup) reads even disconnected cores' trades.

## Shutdown

**Move a divider twice and quit during the first save.** A drag, a committed preference, a dirty model, a snapshot held by the writer and a successful write are distinct observations. In [Auto](workspace.md#restore) the divider can move before release commits it. Reading the saved width on every price tick would snap it back. The shared layout revision carries changes from another window. Fitting the rail to a small window should also work without a tick or a permanent width change.

1. A regular pass polls one outstanding save. A failed class becomes dirty again. After a preset switch, failure to save the preset can defer dependent docks while independent views still save. Explicit [configuration or key saves](cores.md#save) wait for earlier work with `finish_pending`.
2. Closing a view can leave [a download](#when-a-deal-window-competes-with-a-download) running. [Closing the last window](workspace.md#closing) can hide to tray. Neither establishes that the quit handler ran.
3. Ordinary quit records unfinished core updates as abandoned and captures the latest authorities, including eligible dirty or unacknowledged configuration, presets and Auto layout. `PersistenceCoordinator::shutdown` queues the final save behind prior work, gets its own reply, joins the writer and retries failed classes. The ordinary switch-time deferral is off for that last snapshot. An earlier success cannot certify the second drag.
4. Telegram shutdown follows this save, so a long poll cannot hold it up. Exit fills and list-price recording have their own bounded shutdown waits. A crash can skip the entire sequence. Check [which files can be recovered](workspace.md#restore), whether the task returned paused and what the independent core still has on the exchange.
