# From a click to the next visible frame

[Decision map](../DECISIONS.md)

**“I pressed Cancel and the bid was still there.”** Until the exchange removes it, the bid can still fill. Even after removal, the desktop can show the last frame. Follow the same worker through [cancellation and fills](exits.md), order history and presentation.

## Which commands can wait?

At dequeue `recv_fresh` rejects a Cancel that waited too long or crossed a loss of Ready. A stale Start can leave its checkbox edits behind. The next Start checked can therefore run a strategy whose first Start never arrived.

A desktop strategy edit can still arrive late and [displace a newer bid](strategies.md). The same edit from an agent expires like a trading action. Even timely commands can change order. [Cancel can pass a Buy](orders.md) that is still waiting for exit settings.

Losing Ready drops orders already waiting inside that settings sequence. Ordinary full edits can survive a reconnect on the same feed. A core restart clears both settings writers, but an edit still in the inbox can enter a writer afterwards. Replacing the whole feed loses the inbox too.

### Can a history change leave a live entry on the exchange?

Report pages and Cancel share one feed thread. Waiting for room in the writer queue could let Cancel expire while the bid still works. Skipping a page and accepting the next could move the [recovery point](reports.md) past a hole.

`ReportSink::send` stops accepting work for **all cores** on the first refusal. Earlier pages can still commit and acknowledge. Cancel can proceed, but recording on a neighbouring core can remain stopped even after the queue drains.

The [move wizard](cores.md) waits on a separate worker. Its flush request can fail on a full queue without closing the sender. Success covers accepted work ahead of it. A close still in flight from the source can remain missing.

## Who wakes up in a quiet market?

The desktop clears the shared wake signal before `SessionManager::drain` so arrivals during the pass can request another. Telegram and agent requests use the same wake even without market events. A deferred strategy confirmation needs its own deadline if nothing else arrives.

The desktop coordinator resumes on the same foreground thread as drawing. A slow draw can delay matching a stop after a fill while the independent feed handles an already queued Cancel. Station runs its own loop. Changing a desktop timer cannot speed up a stop waiting there.

### Why can one core delay another?

The desktop reads sessions in configuration order. A busy first core can delay the next. Even freeing old order tables matters. If the shared disposal worker falls behind, the manager can stop collecting from every session until it can hand off the retained batch.

A stalled reader also changes which prices survive. `PendingTurns` can collapse intermediate reprices. The last update stays separate because only it overlays the current snapshot. An empty final update can mean a resync replaced the old price. Dropping it could put that price back.

## What did the trader actually see?

A line can reach a visible chart before Orders has the row needed for Cancel. It can already identify a candidate for a [stop at fill](exits.md), but calculating the stop still needs the filled row. Even an empty table can precede confirmation of the core's order list.

For a cancellation, compare the line's `closed_rev` with the revision of that same history in the presented frame. A clock correction can wake the chart through a different revision. A later frame gives only an upper bound on when the line vanished.

**The chart can redraw its neighbours.** Orders can render because its parent did, even when its own observer asked for no work. Compare `orders_obs_notify` with `orders_render` and the shell rate. The [chart's own pass](../ARCHITECTURE.md#rendering) can present without that rebuild. Its text belongs above the chart but below popups. Raising it above the entire scene can draw axis labels through a menu.

### Why did the sound come first?

The feed can recognise a fill before publishing rows. An approach beep works differently. `play_price_alert_sounds` checks current prices when lines or the order table change. A BTC order update can reveal that ETH is still near its bid. A missing BTC price can even delay the first silent baseline for ETH.

### Can opening Assets change the phone?

`note_assets_view_render` affects the whole desktop process. Viewing A lets account feeds including B publish valuations more often when events arrive. The phone can see B's newer valuation if this desktop hosts the bot. With no events, the shorter interval alone does nothing.

## When does a fill become history?

`CaptureTracker` joins partial updates by record number before the database write. A catch-up page can supply missing fields for a later live opening or close. The page alone sends no [opening notice](channels.md). Recording can start before a refused write, while a close card still needs a committed row.

Both live and catch-up commits wake valuation. `ReportRevisionGate` can hold background changes until a live change publishes them together. An earlier trade closing, a rate change or midnight can change the total without advancing the last record number.

### Can an offline core keep the disk full?

Station needs each session's trade list to identify which shared recordings to keep, even with automatic downloads off. If one session still owes a list when the retention pass times out, it protects every market. Removing that session can release old intervals. This protection governs normal cleanup. Under disk pressure Station's `Keeper` can still evict the oldest trades. Disabling a desktop group leaves Station's list alone. [Desktop cleanup](research.md) can read disconnected cores' trades.

## What survives Quit?

Closing a deal window can leave a download running. Closing the last window can leave the terminal in the tray. On actual quit, `PersistenceCoordinator::shutdown` sends the latest committed state behind earlier saves and waits for its own reply. An earlier successful write can miss the last [layout change](workspace.md). Quitting the terminal still leaves an independent core trading.
