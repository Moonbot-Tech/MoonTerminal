# Is it the same core?

[Decision map](../DECISIONS.md)

## Which account inherits the history?

Editing an address in place keeps the connection UID. The [trades](reports.md), drawings, defaults and desktop agent permissions follow that number even if the new service trades another account. Deleting and adding the same address gives it a new UID. When local AI access is enabled, the new row starts readable even if the previous one was denied.

Restoring an older connection list can leave newer trades and drawings on disk. Before assigning missing IDs, `observed_uid_floor` looks for numbers still in use there. Station keeps its own high-water mark across database recovery. Reusing a retired number could give one account another's trades.

### Why did Start reach only a hidden core?

The Profit Monitor header can control the enabled fleet behind a [filtered view](workspace.md). In a mixed group, Start can go **only to a hidden core** if the visible one is already trading. `dispatch_run` skips offline cores and confirmed matches. The core starts [checked strategies](strategies.md). Stopping strategies can leave positions open.

Disabling the row or its group removes the desktop session. The service, its exchange orders and Station's sessions continue. Even a hidden row can count as using a wallet. Deleting it can make that wallet look idle while its bot still trades.

### One wallet, two connections

Two cores can report the same position twice. Assets and the phone choose their visible accounts before combining balances. In Auto, `fold_accounts` needs a shared account identity. Currency wallets count separately. A shared USD wallet counts once and requires a wallet reading. A core's trading allowance can be much larger or smaller.

With no wallet mode reported, the largest usable total wins even if stale. Free funds come from the same row, so reordering equal totals can change free funds. A balance digest only compares copies. Manual refresh can return the core's stored figures before its exchange read finishes.

## What came back?

A filter can save local work while leaving network traffic intact. The core still sends an initial order snapshot with Orders off. Changing a flag in `conn_sig` replaces the desktop client and its queue. Renaming the row leaves it connected. Turning off Orders can therefore interrupt a queued command and also prevent a later [stop from finding its entry](exits.md).

A network break ends the current Ready interval. The next Ready can restore known run state before fresh balances or a confirmed order list. A core restart can keep the client but resets evidence of the process, including the build and [agent approvals](channels.md). A change of market can even change the unit of a retained price.

**A log can be a reply.** The desktop checks incoming log lines for a rejected update or Hyperliquid DEX switch before filtering them for display. Turning off delivery at the core can lose the refusal itself. `settle_dex_switch` can then report a timeout.

### Why can a favourite change the next order?

`SharedConfigSequence` waits for this client's [entry and exit settings](orders.md), then writes a full configuration from its available copy. A second terminal can disable WatchDog marking just before the first stars a market. The star can be confirmed while the stale copy turns marking back on. On Binance Futures the next ordinary entry can then qualify for WatchDog cancellation. Existing order IDs stay unchanged.

### When a failed save changes the destination

Connections and preferences save separately. If only connections reached disk, relaunch can combine them with older preferences. Even after both writes, clearing the recovery marker can fail. Settings adopts that pair, but `core_move_switch` keeps the old live address on error. Relaunch can connect to the new service.

A port change keeps the host reachable from this PC and enables forwarding the address to Station. Only a move schedules immediate follow-up here. The next sync after a port edit can send a PC-only tunnel address to Station and break phone access.

## Which service went down?

Updates queue by resolved IP. Two services at one IP update in sequence. The update suppresses its own loss warning only once sent. A queued neighbour can still open an alarm for the IP. Telegram times each visible core separately, even during first connection.

Silence can stall the queue because installation may still be running. A reconnect alone cannot confirm a named build. Where the core reports a suffix, `verified_outcome` needs restart evidence and the requested suffix. A fresh remote install downloads on the VPS. A successful download on the desktop tests a different route.

## Moving a core while it trades

The wizard prepares a stopped destination while the source can still trade. Settings come from the initial copy. Before each shutdown attempt the wizard tries to refresh a separately obtained strategy list. **Wait repeats the shutdown request.**

An active SellSet, even simulated, can block shutdown. With none, a manual bid can remain on the exchange unless the core cancels entries on exit. It can fill between processes with nobody to place its take or watch its stop. For a known installation the wizard checks the service and disables autostart. With only network access it can accept repeated silence after sending shutdown. An outage can produce the same silence while the old bot keeps trading.

### Did the last close move?

The desktop rebuilds history from its own replica after stopping the source. An earlier trade can close without changing the last record number or count. `ReportStamp::ended_at_stop` checks that the same caught-up session lasted until shutdown and lost Ready just once. [Flushing the writer](runtime.md) covers accepted changes only. Missing continuity, an unknown database epoch, open rows or a conflicting source summary call for review. Matching counts cannot compare row contents.

Once launch was attempted, retrying the copy could overwrite newer trades. Recovery checks the destination before continuing. Strategy delivery, redirecting the desktop and updating Station can fail independently after launch. The unchanged UID can keep the old trades visible here even if they never arrived there.

## Can renaming A change a pending stop on B?

Pushing a changed name to Station calls `restart_and_report` for **all of Station**. A local rename or a sync already satisfied leaves it running. A phone bid on B can survive on the exchange while Station loses its [tap receipt and pending stop at fill](channels.md). A stop already applied by B survives Station's restart.

Station chooses feeds at startup. Reports alone can answer yesterday's profit without supplying open orders. Reload keeps that choice. Changing the tuner's minimum recording time after close can reach Station by reload through `station_min_tail_sync`. It extends recording only beyond the margin and model minimum already in force, changing which [alternative exits](research.md) can be evaluated.
