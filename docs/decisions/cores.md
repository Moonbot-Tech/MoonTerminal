# Is it the same core?

[Decision map](../DECISIONS.md) · [Address](#which-address-changes) · [Settings disappeared](#which-copy-can-be-restored) · [Reconnected](#what-came-back) · [Balance counted twice](#one-wallet-two-connections) · [Start](#what-did-start-start) · [Alarm](#warnings) · [Update](#updating-three-cores) · [Key replacement](#installation-local-services-and-keys) · [Move](#move-with-history) · [Station](#station)

Two services share a VPS and trade one account. Move only A:5001 to B:5001, leaving A:5000 alone. What can still fill on A? Whose history follows the move? Which service will the phone reach?

## Identity

| Follow this question | Keep these identities apart | A change that exposes the difference |
|---|---|---|
| Whose history and defaults? | The saved UID becomes the runtime core ID. A different [price provider](market.md#provider) leaves the order, its strategy and [report](reports.md#identity) with the trading core. | Edit the address in the existing row, then compare deleting and re-adding the same address. Only the edit carries that row's UID through. |
| Who can receive a command here? | `SessionManager::reconcile` needs an enabled row in an enabled group. A [display filter](workspace.md#scope) can hide an active session. | Disable a desktop group. Its local clients go away. Exchange orders, remote services and [Station sessions](runtime.md#can-an-offline-core-keep-the-disk-full) continue. Saved rows can [protect local tape](research.md#which-tapes-survive-cleanup) yet lose their [phone chart](channels.md#when-the-order-disappears). |
| Which client has the current snapshots? | `conn_sig` includes key, transport, feed options and the parsed override. Hostname case or padding need not matter. A subscription change alone can replace the receiver. | Turn off log delivery vs rename the row. The latter updates even the log label without reconnecting. Only the former needs a new client. |
| Which process took an instruction? | A service can restart behind an unchanged endpoint and SDK client. Replacing the local client alone leaves the service running. | Compare [which replies and commands can survive](#what-came-back) before accepting a delayed receipt. |
| Which machine or account? | Server alarms and update queues use resolved IP. Service control uses an installation and port. [Balances](#one-wallet-two-connections) use wallet identity. [Station](#which-server-and-which-listing) allocates its own UIDs. | A:5000 and A:5001 can share an alarm and a balance but need two updates, in sequence. |

Session traversal follows configuration order, including reinsertions. It can decide [provider ties](market.md#provider) and [which feed gets served first](runtime.md#wake-and-fan-out).

`CoreOrder` sorts the display by name or insertion without reconnecting. A new unsaved row sorts as newest. For equal readings check which order the caller used.

### Which address changes?

`CoreTarget` combines host and port independently. With A:5000 in the key, `:5001` gives A:5001 and `B` gives B:5000. A readable key with no host defaults to localhost, a missing or zero key port to 3000. An override cannot repair an unreadable key.

Resolution favours IPv4. With only IPv4 answers the client can still dial the name, while the selected IP groups the server until another feed attempt. A local tunnel can coexist with a direct station route because only `endpoint_to_station` exports the override.

Server commands travel through a separate administrator connection. The service is located by its MoonProto port. For a stopped installation check the candidate directory, unit and port evidence. A reachable host alone cannot choose between two installations. The command gate allows logs and service control without `mb`. Application status, login retry and exchange changes need it.

* Editing the connection sends future traffic elsewhere. Stopping the selected service affects **every** client. A worker generation and its target guard returned events. Even discarding an old response cannot recall an instruction the service has already received. Recheck the target when a confirmation was open or a command was waiting during the move.
* Changing the port in Server Commands keeps the host this PC can reach. The service can already have moved even if [local saving failed](#which-copy-can-be-restored). An exchange switch returns new connection parameters to the same row.
* Changing egress changes the route **from the core to the exchange**. A running service restarts to use it. A stopped one takes it on its next start. The administrator address need not change.

**PC tunnel, direct connection from Station.** Changing the port in Server Commands can cut off Station as soon as the old listener stops. Both a port change and a move enable forwarding of the new address. Only the move schedules [Station follow-up](#what-can-change-during-a-write) here. The next sync after a port edit can send Station the PC's tunnel address, leaving that core unreachable from the phone.

## Save

A draft with an invalid key can show a green dot for the **saved** connection. Save settles [pending snapshots](runtime.md#shutdown), prepares password and [key changes](#installation-local-services-and-keys), assigns IDs, validates and writes before adopting the new configuration and reconciling sessions. [Working settings on a core](#whose-edit-reaches-the-core) have their own echo.

An unsaved connection can share a temporary number with [a different live one](workspace.md#where-a-draft-stops-being-private). `ensure_uids` assigns both identifiers before persistence. The editor needs the normalized IDs too, or the next save can address different history.

`merge` starts from encrypted connections. A row's UID selects its metadata, with a name fallback for old unnumbered rows. Stray metadata cannot bring back a deleted connection. A surviving connection **without** properties can come back enabled in a default group. Starting over at login can leave preferences without connections. A saved group can still remember a missing member. [Local agent access](channels.md#agent-requests) also follows the UID.

With no connections, [newcomer protection](orders.md#which-preset-pays-for-the-order) remains pending. Only the first connection's group qualifies, and only if its defaults are untouched at Save.

### Which copy can be restored?

| Last successful step | What is live or recoverable |
|---|---|
| Theme, order style or hotkeys | These separate files can already be newer than the adopted configuration. Detect badges are best effort after the pair. |
| Wrote `servers.enc` | `ServersOnly` leaves Settings on the old live config. Restart can pair new connections with old `settings.toml` and retry saving the merge. The marker blocks backups and contains no previous values. Compare [window recovery](workspace.md#restore). |
| Wrote both files but could not clear the marker | `MarkerPending` reports an error. Settings adopts the new pair. A [move or port change](#which-address-changes) keeps the **old live address**. The next launch can use the **new address** before any retry. |
| Saved only a chat binding | `save_telegram` needs a writable, uninterrupted configuration and unique assigned UIDs. It replaces the encrypted aggregate only. [Station access](channels.md#ownership) has a separate owner. |

A missing settings file beside existing connections, a corrupt one successfully set aside and a temporarily unreadable one can all yield defaults on screen. The unreadable file is protected against later writes from this process, including chat and exit saves. A reset or sealed settings source also prevents the scheduled copy from publishing those defaults or pruning good snapshots while the problem is recorded.

**An older key after a 12:01 UTC save.** The noon backup may already exist. Save creates none. Startup catches up the last due slot. Pre-migration copying uses that slot too. Scheduled backup locks and rereads both files before publishing them together.

Strategy backups run separately from committed history, with an additional manual copy. A shared date cannot establish a common trading instant. Normal retention is seven UTC-noon periods.

**Restore settings ending at UID 9 while a deleted UID 10 survives.** The desktop loads migrated paths and computes `observed_uid_floor` from reports, strategy history, order traces, exit fills, layout, chart tabs and figures **before** loading connections. The stored counter, both files' largest UID and this floor constrain the next allocation. Loading itself can assign and save a missing ID. Raising the floor afterwards could give another account the old trades or drawings. Unreadable desktop stores can contribute nothing. [Station retirement](#what-can-change-during-a-write) has a different failure rule.

### Whose edit reaches the core?

The compact queue sequences [entries](orders.md#dispatch) with exit settings and list edits. An ordinary full write waits for that queue, overlays touched sections on the available snapshot and sends the **whole** configuration. Its echo checks just the affected fields or favourites. A second writer's unrelated change need not invalidate that check.

**Who waits for whom?** An agent's settings patch requires **both** writers idle at submission. A later compact edit can start while the agent is still awaiting its echo. [Observing that reply](runtime.md#feed) during compact work gives no permission to send another patch.

**Where did the retry start?** Losing Ready drops the compact queue and ends the agent's confirmation wait. Ordinary full edits survive. Starting another `live::run` on the same feed resets their wait and retry counts. Replacing the feed itself, including by changing subscriptions, carries neither queue over. A packet already sent cannot be recalled.

Suppose one client turns off order marking for the watchdog. Before the second receives that change, it stars a market. Its full packet can put the old marking permission back and still get a correct favourite echo. With ordinary Binance Futures marking, the next entry can become eligible for [watchdog cancellation](exits.md#scope). An order already on the exchange keeps its old ID. Checking the star alone misses the effect.

Working settings can enable automatic start, detection and strategy startup after reboot while disabling restoration of the old run state. A full import has its own apply and save path.

Expert settings keep an unsaved change while each adjacent selection overlaps. Start with `CancelBuysOnExit` off on A and B. Tick it on A.

* Select B directly and the edit is dropped.
* Select A+B, then B. The edit survives both changes. OK can send it only to B if B's data is fresh. On B's graceful shutdown even manual entries can be cancelled and delayed entries omitted from recovery. Quitting MoonTerminal alone leaves the remote core running.

The [compact editor](workspace.md#import-and-edit) can send changes before OK. A delayed edit still belongs to the original core and process. Cross and isolated leverage describe one choice. Telegram notifications can change independently.

When editing a blacklist twice, distinguish [pending local text from a newer remote change](strategies.md#what-undo-can-remove). Hiding a removed temporary ban and confirming a new one are separate decisions.

## Readiness

Startup spreads active connections over 0–1.5 seconds. A single core starts immediately. An address may appear before any reply. A temporary name lookup failure can recover on retry. An unreadable key or malformed override needs correction. `diagnose` distinguishes local bind failure, silence, a stalled initialization step and an explicit refusal. Bytes received alone establish very little about the account.

`Connected` can precede initialization. At first connection the SDK publishes initial state and buffered events before Ready. The terminal announces an empty initial strategy set. An account feed asks for licence, working settings, position mode, balances and subscribed chart alerts. A usable command channel can coexist with unknown strategy state, no first balance and [history still waiting for a writer](runtime.md#when-history-is-readable-but-recording-is-off). Even a table already drawn can precede [order confirmation](runtime.md#rows).

### What came back?

`conn_epoch` advances **once on leaving Ready**. Five Connecting messages in a single outage do not prove five departures. Leaving Ready removes the live build, unconfirms run state and marks retained settings, balances and telemetry stale. A retry keeps the reason the previous attempt failed until Ready. `begin_connection_attempt` also clears endpoint, startup measurements, Problems and folder support, quota, expiry, Telegram and WatchDog state. A manual rebuild preserves the time of a loss already under way.

**Disable a feed to save work.** Changing the selection reconnects the row. Turning off Strategies can leave a [Manual choice usable until relaunch](strategies.md#when-the-pinned-manual-disappears). Turning off Orders can prevent [a subsequent stop](exits.md#matching-a-later-stop-to-one-order) from finding a new buy.

| Event | What can be used again | What changes for the trader |
|---|---|---|
| Link resumed to the same process | `Connected { fresh: false }` restores Ready directly only if initialization already finished. The retained SDK snapshot can republish each half of run state this process had actually supplied. Balances, settings and open report rows are requested again. | A known Trading state can return before the new balance. The [core Telegram editor](channels.md#ownership) still needs a fresh snapshot. Station can rebuild its client for fresh strategy data. |
| `ServerRestart` on the same market | The SDK client can stay. The feed clears both settings writers, resets run evidence and update progress, and withholds the departed build. The store changes the operation incarnation and clears account and wallet snapshots. | An OK still in the [feed inbox](runtime.md#feed) can reach the replacement. A Buy queued in the old Ready interval expires. [Agent approvals](channels.md#what-did-approval-authorize), wallet arrival times, order-line requests and the [installed version](#updating-three-cores) all need new evidence. |
| `MarketChanged` | Exchange, base currency, DEX or Predict mode changed. The account is another question. The feed clears both settings writers and requests a new client. | The old price may have the wrong unit. A 64-entry switch log gives windows separate cursors so pinned, numbered and detached charts can close. Provider identity can remain through the replacement delay. |
| Catalog grew abruptly | Once armed, at least 20 additions comprising at least a quarter of the resulting list can trigger a refresh. Compact whitelist expansion bypasses this test. | Refresh alone does not close charts. Repeated automatic replacements for one UID are spaced at least a minute apart. |

**Confirmation overtakes the restart.** Lifecycle and domain events drain separately. A new identity can arrive just after the lifecycle drain and be consumed before its `ServerRestart`. `RestartIdentity` remembers that confirmation across the gap. Requiring a second one can hide the installed build and delay [saved chart reads](reports.md#picture). A confirmed restart also reopens chart archive requests on the retained client. With no confirmation for 120 seconds the feed requests replacement. First connection has no departed build to protect.

**Same UID, fresh enough for what?** After reconnect, pulling [keyboard bindings](workspace.md#follow-an-imported-value-into-the-order) needs a fresh full configuration. A summary leaves the old one stale. A [detect ring](market.md#one-detect-several-decisions) can repeat the old batch revision with a new event sequence. A [queued click](runtime.md#feed) still belongs to its original Ready interval.

### One wallet, two connections

Two cores reporting the same long of 2 can contribute 4 to a merged [screener row](market.md#which-account-opens). Assets and the Mini App fold account readings **after** choosing their visible scope. A row shows its trading balance, while the total can use an explicit wallet reading. Even an unpriced trading currency can have a usable reported USD wallet. `account_merge_key` can fall back to the account saved with a retained balance so reconnecting does not automatically count a second wallet.

| Same account, two Auto rows | Which free and total count together? |
|---|---|
| No shared account identity | Each contributes independently. Separate forces this choice. Exclude removes the row and its vote about wallet mode. |
| Neither reports a wallet mode | `fold_accounts` keeps the largest usable total even if stale, taking **free from the same row**. With 30 / 100 and 70 / 100, the first wins. Reversing the inputs changes free while the total stays 100. |
| Shared USD wallet reported | Only reports of that wallet qualify. A live 30 / 100 beats a stale 70 / 105. A silent sibling's trading credit cannot stand in. |
| Currency wallets reported | Group by currency. A missing currency stays separate. A current reading outranks a stale one, then an explicit report outranks an inferred one. A retained shared wallet cannot supply a currency balance. |

Current reports of mode take precedence. Among equal sources Shared USD wins a disagreement, avoiding double counting. A wallet with no usable candidate can still make the total incomplete. Check the grand total, per-exchange totals and individual rows with the same [selection and access](workspace.md#scope).

#### Which balances are outside trading?

**Outside trading** asks which wallets no known core uses. With only a futures core, 100 USDT on Binance spot can count in full even if 70 is held in orders and only 30 can be transferred. Add a spot core for this account and compare three actions at the same low display threshold.

1. Hide the ready spot row. Wallet usage still includes it even with strategies stopped.
2. Disable the connection and keep it listed. An unidentified account that might use this wallet prevents attributing those 100 to idle funds.
3. Delete the connection. The 100 can reappear while that spot bot still trades on the VPS. On Bybit the same field names would mislead. Spot denotes Unified Trading for both markets and Futures denotes Funding.

#### Did the core ask the exchange?

A balance digest compares two copies. A mismatch can bring the core's current memory. If the core missed an exchange update both copies may agree and be old. Explicit refresh additionally schedules a later exchange read, so the first full answer need not include it.

Account reconciliation coalesces status or filled-quantity changes. A price move can change the [desktop and phone valuation](runtime.md#is-the-panel-doing-the-work) without another exchange read. A full balance snapshot satisfies one request, a spot wallet answer the other. The respective minimum attempt intervals are 3 and 10 seconds. Neither is a fixed exchange polling rate.

Transfer timestamps record arrival per wallet list. A failed spot lookup can leave the core resending its previous list with a recent arrival time here. Check the amount actually available to [sell or transfer](exits.md#the-account-view).

### What did Start start?

Bot started, automatic detection and strategy trading are independent. A running bot can be in manual mode. Two requests to turn detection on ask for the same value. The group Trading button goes through Start checked or Stop strategies. Neither starts a system service.

**Only A is visible, only B receives Start.** A trades, B has stopped strategies but a display filter hides it, C is offline. The A row offers Stop. The header sees the enabled fleet before display filtering and offers Start on mixed state. Dispatch skips C and confirmed-running A. A reachable core with stale or unknown state can still need the command. Sent counts local queue acceptances.

The core applies and echoes [the sending client's pending checks](strategies.md#checked-running-and-allowed-to-trade) before starting checked strategies. The receipt alone cannot tell which strategies started. Stop need not close positions. Conversely [an Assets sale](exits.md#two-sides-of-one-close) can restart the bot and lift automatic suspensions before the sale succeeds. A suspended strategy can then enter elsewhere. A stopped one cannot.

A matching state or a new applicable trading receipt can end the five-second UI wait early. A later state still updates the display. The [15-second queue test](runtime.md#feed) is independent. A stale Start can lose the action but retain its checkbox edits. An [alert change](market.md#alerts) follows its own rules.

**Restart is a process command.** A refusal names the request UID. Completion requires a changed connection epoch and Ready for both connection and startup within ten minutes from send. A full reconnect can lose evidence of the old process token. This wait can therefore finish on weaker evidence than an [update to a named build](#updating-three-cores).

### Warnings

#### Which clock opens an alarm?

A:5000 and A:5001 disappear. Only A:5000 was sent an update. `refresh_link_warnings` excludes the core in Sent or Waiting. Its queued neighbour can still open an outage after five seconds away from Ready, including time spent reconnecting. Even one previously working port can put the IP in alarm while the other answers. A second loss at that IP can extend the same episode. Two IPs can open two episodes within the five-second sound limit. [Telegram](channels.md#which-event-starts-the-clock) runs a different timer per visible core, including first connection.

| What was happening at the drop? | When can a real loss become visible? |
|---|---|
| First connection, manual reconnect or ordinary network break | First connection has no earlier Ready to lose. Replacing a working feed locally preserves an existing outage without starting a new loss timer. A failed or disconnected replacement after a working connection can still be reported. While resolution has no address, the last IP can keep an **open** alarm alive but cannot start another. |
| Explicit process restart | The [request's own wait](#what-did-start-start) suppresses loss until it settles, is refused or expires. A service restart instead gets 180 seconds from the actual call. A matching refusal withdraws that grace. A pre-existing outage cannot borrow it. |
| Compact or spot currency request | `expect_engine_switch` allows a drop within 30 seconds. An already matching Compact setting buys no wait. A currency success reply can mean the link stayed put and ends the exemption. A refusal or a missing reply while still Ready can end it too. A timely drop can grant a new 180 seconds for Compact or 65 for the market switch. |
| Observed market switch or pending DEX switch at loss | The market wait covers the one-minute client replacement throttle plus five seconds. Its purpose differs from the ten-minute explicit restart wait. |

A coincident outage and an unanswered switch can look identical at the moment of loss. Move the drop from just before to just after the 30-second deadline with no earlier reply. Only the timely drop gets the longer recovery period. A blanket delay for everyone sharing a host would hide the second bot's outage.

`CoreWarnEngine` samples the latest state when the **monotonic second** advances. A short change can fall between samples. A slow coordinator can skip seconds without supplying a whole streak of bad measurements. An episode records wall time at opening and uses elapsed duration to derive its end. A clock correction can shift its [chart position](market.md#layers) relative to other markers. Quiet mode can suppress playback while leaving the episode intact.

#### The ping is still high but the colour recovered

* `round_trip_ms` measures terminal ↔ core. `order_api_latency_ms` measures core → exchange. Each uses the older half of its own window and needs at least five reference samples. The first yellow or red reading holds the prior baseline through a continuous slowdown for up to one hour. Only sustained red opens a warning. Missing data breaks the streak but can preserve the reference. A new IP resets both. A jump from 10 to 40 ms can therefore look normal later without a faster link.
* CPU uses the maximum of averaged **system** readings on an IP, then checks duration. Memory compares one process against its own rolling minimum. During loss, a retained Compact setting supplies neither CPU nor latency.
* Expiry and quota use standing values while available. The key keeps ageing while offline, quota can recover independently. A recent countdown, a local date lacking an offset and signed absolute expiry are different inputs. Check the Bybit correction before using a mirrored expiry. The phone shares the short connection diagnosis.
* Problems come from the core. Refresh, clear and test act on that source. Network sound compares newly confirmed kinds after initial load and throttles per core for five seconds. Clearing Problems cannot close an independent local episode.

#### Where did the graph go?

The warning snapshot fixes membership at opening. The writer captures per-core series for the server's roster **at close**. Move B to a different IP between those moments and the two lists can differ. Only closures from this tick are offered to storage. An unavailable store or disabling the warning axis during an episode can leave no persisted row. Hiding the chart alone does not disable storage. API expiry and quota have no series.

A short episode can save a partial minute on either side of its start, then replace the slice. Hover can read the ring until it rolls over. Daily pruning can leave episodes without slices after 30 days. History depends on UID and IP sets plus store revision. Sorting preserves scope, moving can change it. Discard superseded reads, retry current errors and clear stale rows on empty success.

## Updates and moves

### Updating three cores

A:5000 and A:5001 queue behind one another. B:5000 can proceed. Admission needs a session, Ready, a version and endpoint, with no attempt already live for that core. `pop_ready_lanes` checks the address again. A queued core can move lanes. An **active** attempt stays anchored to its original lane, but its new IP can hold back a neighbour there too. A Ready observation during such a conflict resets that queued neighbour's earlier unavailable interval.

| What happened? | What can be inferred? |
|---|---|
| A queued core first reaches the front while unavailable | Its three minutes start at that observation. Waiting behind another update consumed none of them. Failure here can stall the IP even though nothing was sent. |
| Version request reached the feed | Addressed updates from 7.73 N6 carry a request UID, stages and a reply to the initiating client. A legacy broadcast or log line may belong to a different terminal. The legacy named-build rejection path does not apply to a generic release. Manual and automatic core updates can wait differently for exits. |
| No departure from Ready | Silence gets three minutes from send. Seeing this addressed request downloading or preparing allows fifteen minutes from send. An explicit refusal or recognized failure frees the lane. Silence can stall it because installation might still be under way. |
| Link returned | Wait for connection and startup Ready plus a published version. If the same request is still downloading or preparing, return to Sent with the **original** clock. A fresh connection cannot grant a second fifteen minutes. |
| Timed out or quit | Clearing a stalled lane releases other cores. Retrying the attempt can issue another command. The waits and recorded durations use elapsed time. An orderly [quit](runtime.md#shutdown) can record Abandoned without stopping work on the VPS. |

**Which build counts?** A selected release number must still be newer and match any reported prepared package. Zero means none prepared. With no preparation information, Release and ReleaseVersion(776) send the same release command. From 775 to 777 the first succeeds and the second becomes WrongRelease. Returning to the same process at 775 can simply be Unchanged. A confirmation showing the highest offer can conceal different per-version memberships in the fleet list.

For a named build reporting a suffix, `verified_outcome` requires restart evidence **and** the requested suffix, even if the number changed. An explicitly empty suffix counts as reported. Without suffix support a changed number or a restart at the same number can suffice.

The queue observes a change to `report_traces_epoch`, also advanced on a market change. It is stronger than a mere break in connection but cannot by itself identify the installed package. Compare [what came back](#what-came-back) before changing the publication of build or trace state.

### Which machine changes?

| Operation | What the trader waits for |
|---|---|
| Fresh core install or archive restore | The wizard passes a URL to a remote installer. The VPS downloads it. Local Linux runs the installer locally. Local Windows downloads the package and verifies the installer signature on the PC. A browser download on the PC tests just one route. A running core's own update uses the connection above. |
| Terminal release | Discovery starts at launch and uses 15-minute windows. A transport failure can get another chance in 15–20 minutes. Server refusals and rate limits have separate waits. A full first page of 100 releases can need the second or its valid cache even with a newer tag in sight. A higher or equivalent version can be there too. The same discovery can affect the assessment of Station's version. |
| Station release | Automatic selection respects the newest known controlling terminal. Without a reported terminal version that ceiling is absent. Manual choice is separate. Shutdown can leave an unfinished check without waiting for the network. Installation has different obligations. |
| Linux packages | The unit is the **host**. Where MoonBot already manages packages, Station leaves them to it. A Station request carries the revision the trader saw and may lead to reboot. A command through one core can affect services absent from this terminal. |

**Update the terminal during a core move.** On Windows and Linux all windows share an installer. Starting a move during installation is blocked. In the other order the update button warns and lets the trader proceed. A successful handoff calls Quit directly. The [final save](runtime.md#shutdown) can run without offering to apply the open Settings draft. macOS opens the installer image and keeps running.

**The new terminal failed at startup.** On Windows and Linux the helper waits for commit and old-process exit. Launch, startup and health acknowledgements are distinct. Health precedes opening portable storage for migrations. Before that boundary the helper can restore the old executable. Later it could meet a new schema.

Rollback, notice delivery and backup removal can fail independently. A local agent can keep the old file in use on Windows.

**Reboot with a waiting hook.** Cancelling entries for maintenance and then resuming Start in the same process does not replay a hook saved for restart. After a real restart with no recovered trade and eligible funds, market and strategy, 5% below a new reference of 80 gives 76 instead of 95 from 100. A cancelled ordinary limit has no such recalculation. `CancelBuysOnExit` can prevent recovery.

### Installation, local services and keys

An archive initializes a destination. Control of a live source requires [a move](#move-with-history). `core_new_event` reuses a connection only when key and host/port match. A neighbouring port can create a second row. The wizard saves the row, checks exchange login and the listening endpoint and waits for Ready **on that UID**. An installed, running service can remain unreachable from this PC.

A loopback address and installed port identify a local service. A nearby Classic process does not qualify. A second row can still point at the old installation after a move.

* Linux autostart needs an enabled row and group. Start can move a stopped service off an occupied port. `move_and_start` rewrites the local key without enabling [Station forwarding](#which-address-changes). Restart goes through the service.
* Windows discovers services at launch. Restart can ask a connected core over MoonProto and use the local channel otherwise.

[Closing the last window](workspace.md#closing) with a running local core and visible tray icon can leave sessions alive. Quitting there ends the terminal. The service continues independently.

**The new connection key was sent but there is no acknowledgement.** The change concerns the selected exchange. A move already carries its starting key and an update watches for a departure, so either can prevent a key change. Save both keys before asking. An open Settings draft takes pending changes from the saved configuration. A reboot can then try the replacement first.

* The old link remains Ready for 30 seconds. Keep the confirmed key, including if the request never left.
* The link goes away. Try the replacement, alternating after 40 seconds for early attempts and 120 later. Initialization progress means a key was accepted, so allow it to finish. Ready settles the key actually dialled.
* The row is disabled. An unresolved pair waits. `Unsaved` retries persistence of an already known result. [Forwarding it to Station](#what-can-change-during-a-write) is another operation.

### Move with history

**At 12:01 record 82 is open. At 12:03 it closes and record 83 appears. At 12:05 the source stops.** The desktop wizard can include both changes. The settings snapshot, strategy list and trade database are taken at **different times**. Keeping the same local UID can leave old trades visible on the PC even if the new installation lacks them.

1. `Plan::build` chooses the exchange, takes the settings and tries to read the strategy set. The exchange determines which database the destination opens. An archive naming a different exchange can stop the move here. The wizard stages a **stopped** destination with the report pending. It refuses to combine an archive's own database with a rebuild from the replica.
2. While installation runs, the source can trade. Before each stop attempt the worker refreshes a previously obtained strategy set. A failed refresh warns and keeps the earlier copy. If the first read fell back to a strategy file in the archive there is no independent set to refresh. Late edits to ordinary settings are outside this second read.
3. Before shutdown the wizard takes an [order reading](runtime.md#rows) and a [report reading](#during-a-move-with-a-final-report-copy) from the terminal's existing session. A separate client asks the source to stop. A [partial fill](exits.md#phase) can look like an entry here and a position at local Stop. Report completeness has its own evidence.
4. After deciding the source stopped, the worker disables local autostart where applicable, reconnects to the prepared installation, waits for the report writer and copies from the replica. The destination is checked again and the old source rechecked before launch. Exchange login, strategy delivery, cleanup, redirecting this PC and updating Station are later decisions.

#### Can the old service trade again?

An unfinished SellSet, even simulated, can hold shutdown. A zero count still says nothing about the bids. Without an order snapshot the count can be unknown. A resting bid can fill between processes with nobody to place its take or supervise SL. A delayed entry may exist only in the old process. Check [exit policy](#whose-edit-reaches-the-core), recovery data and exchange quantities.

`StopRequested` appears before the last connection check. The client can still find a reconnect and send nothing. Even `NotReached` can mean either no contact before sending or a loss **after** sending on the known-service path. `stop_old` then checks that service.

`request_stop` has no positive shutdown receipt. After sending, it waits up to 45 seconds for loss on that connection. A refusal leaves the installed destination stopped. **Wait repeats the shutdown request** after 30 seconds, including another strategy refresh. Retry can advance that attempt. This matters if the last take fills while the trader is away.

| Source evidence | What permits a start? |
|---|---|
| Bound local installation | Wait for the service to stop. Disable autostart and recheck before starting the destination. Even a second enabled Linux row is subject to the service autostart check on the next terminal launch. |
| Verified remote installation | Identification needs the actual service, port and connection key. After loss or inability to reach it, check that same installation, allow up to 45 seconds for final writes, require an inactive service and free port, disable autostart and verify again. A new owner of the port invalidates this evidence. |
| Network only, sent request and then lost contact | Three unanswered handshakes of up to 30 seconds each, ten seconds apart, can count as stopped. A coincident network failure can satisfy the same test. Failure to create a probe locally counts against silence. Autostart remains a separate risk. |
| Already unreachable, no service evidence | A settings download cannot establish that shutdown was sent. The wizard needs the trader's check and renewed silence or a retry. The command-line move stops here. A renewed answer before launch blocks the move. |

#### During a move with a final report copy

**Keep record 83 identical, vary the close on 82.** The same last number and count say nothing about the earlier close. `ReportStamp::ended_at_stop` compares the initial and pre-request observations. Both must show a subscribed, caught-up Ready session without outstanding sync and the same operation incarnation and connection epoch.

The post-stop observation must show that incarnation out of Ready, exactly one epoch later, with no outstanding sync. An earlier blip or a missing reply to the worker's observation request can make the copy uncertain even if the final rows happen to be correct.

The [writer flush](runtime.md#can-a-history-change-leave-a-live-entry-on-the-exchange) has 30 seconds and can fail before any copy. The rebuild reads schema, cursor and every row of **one local UID** in one transaction, including open and hidden rows. The high-water mark is the greater of the largest row number and the next cursor minus one. Removing high rows must not let a new trade reclaim an old number. Preserve the database epoch too.

* An automatic continuation needs that continuity, a writer, a copied database with a known epoch and no open rows, and no disagreement with any available stopped-source summary. Where available the summary checks epoch, count, open count and high-water mark. It can veto a copy. It cannot compare all row contents, and its absence alone does not require manual review.
* With no rows to copy or inconclusive evidence the wizard offers review before starting. A lost close need never have reached the writer. Retrying the flush cannot fetch it from a stopped source. Compare the last trades with the stopped database before accepting a possible gap.
* The command-line move has no live subscription to establish continuity. It rejects an incomplete rebuild and still asks for verification on a matching one. Starting an already prepared directory separately retrieves neither the final database nor the strategy set.

#### What can be retried after a move?

The backend owns the worker. Closing a wizard leaves it running. Explicit cancellation stops further work and can still suppress a pending desktop redirect. It leaves both installations in place and cannot undo a shutdown, launch or strategy write already delivered.

| Last known action | What a retry can safely distinguish |
|---|---|
| Staged, no launch attempted | `next_action` permits the copy only on an untouched destination. The installer checks inactivity and the unconsumed setup key before and after upload. Stopped **after trading** is different. An old upload could destroy newer history. |
| Launch sent, reply lost | Inspect the destination. Continue on a running service. A stopped one can require a new start. Neither branch rewrites the report. On retry, confirm a new start or strategy replacement and recheck the source. |
| Service started | The wizard waits for login and a listening endpoint but can continue with a warning even if that check fails. Strategy carry follows startup. A required write can fail after partial application. An optional carry with no confirmation needs a separate check. A cleanup warning for `KeepOrdersAfterCrash` can coexist with a running service. |
| Desktop save failed | The destination can already be trading. `core_move_switch` updates the live connection and open draft only after a clean save. It keeps the key and UID. Check [what reached disk](#which-copy-can-be-restored) and retry just the address switch. |
| Desktop redirected | [Station follow-up](#what-can-change-during-a-write) can still fail or find no match. Check which endpoint serves the phone, which process owns orders and whether the newest trades are present there. |

## Station

Station has its own sessions while the home PC is off. The terminal uses a helper for administration. An answering helper, a running Station process, its link to a core and that core's exchange login are four separate observations.

### Which server and which listing?

Removing Station keeps the verified server login for core administration. Forgetting the server removes that local association too. A failed read of saved hosts cannot establish that no Station owns the bot.

One host can have several installations. Match a changed fingerprint to the server shown. A delayed login reply belongs to the window that requested it, even if another wizard now awaits exchange keys. Compare the live backend, original draft target and current saved record before sending.

A missing status field need not mean an older helper. Check override support directly. Host firewall changes can affect neighbouring services, including staged ones.

The optional `terminal-config` probe reads local settings. Station sync compares against the live server. The CLI does not supplement that list from a local file.

#### Local core 4 is Station core 19

Another local connection can be numbered 19. The editable list and a command can resolve that number differently.

| Consumer | Which rows qualify and how are they matched? |
|---|---|
| Local session | The row and group must both be active. The Station comparison checks active real keyed rows, even if their local group is disabled. A saved key read takes row activity and transport from disk. Missing metadata can default a row on. A read or parse error stops that read. |
| Editable comparison | `reconcile` reserves address matches first. For peers supporting overrides, a fingerprint unique on both sides can identify an unmatched endpoint edit. A PC-only override and a peer lacking override support use the address in the key. An endpoint duplicated locally can still yield a proposed pairing. |
| Viewer grants, groups, notification rules and strategy history | `station_uid_for` needs a unique address on **both** sides. Key equality cannot grant access. Callers using `trace_cores` include even disabled keyed rows, so disabling a duplicate may leave the ambiguity intact. See [which notices transfer](channels.md#which-notices-follow-the-bot). |
| Recovered order lines | `trace_uid` allows same-number fallback only when the peer explicitly lacks listing support. A supported empty list gives no match. No answer yet calls for a read. A disabled but listed core can still have [lines to recover](reports.md#picture). |

`observe_bot` retains the listing and UID floor on missing status. A supported empty list replaces earlier knowledge. Reconcile even when the table is hidden because navigation, counts and pending removal can consume it.

### What can change during a write?

1. A bulk push adds and updates. Station-only rows remain. The job rereads the live listing and saved local keys. `selected_changes` can skip an update already applied at the same destination, refuse a changed target or allocate a different number for an addition. Removal rechecks ownership, name, address and UID and requires another core to remain.
2. **Only 8 and 9 remain, but the replica remembers retired UID 10.** Station raises its saved floor under the report lease before recovery can set the old database aside. A database not yet available can leave the configured floor in use. An actual read error can block additions. A fresh replica plus a recovery snapshot but no saved watermark can still leave allocation blocked after restart. A configuration ending at 9 cannot replace the 10 from `station-core-uid.txt`. Compare [desktop allocation](#which-copy-can-be-restored).
3. A preliminary merge can reject a bad plan. `write_cores` merges again against the file being replaced and reserves the numbers before writing credentials individually. A later key failure can leave earlier writes in place. Undoing additions requires a previous file and an unchanged target. First install has no previous file. An unreachable host can defer cleanup to the next push. Removal commits configuration before removing credentials. A cleanup error can therefore leave a row already gone.
4. A move or key change uses `Job::CoreKey`. It compares **the one saved row** against Station and updates an existing match only. Changing both address and key can leave nothing to follow. An older peer can still dial the embedded address. Even a row judged Same can report that an override was not sent. Check the actual route before trusting the [phone chart](channels.md#phone-chart).

A background read and an operator command can share a queue. Match the result to the accepted job. A status read after an automatic tape write cannot settle a failed time-zone write. Retrying each on the other's failure can create permanent traffic. No target yet differs from an unreachable target.

### Can renaming A change a pending stop on B?

A local rename leaves the Station process alone. A push already satisfied at the time of comparison can skip the write. A real upsert calls `restart_and_report`. The helper's start command **restarts the whole Station**, including the bot serving B. Changing a tape window by reload keeps the process.

Suppose a phone bid on B is waiting to [pin SL at its fill](exits.md#matching-a-later-stop-to-one-order). Restart loses the in-memory wait and [tap receipt](channels.md#the-order-was-sent-and-the-answer-was-lost). The exchange bid can still fill. B can apply its current settings without the requested pin. Compare an SL already accepted by B, a Telegram transport restart, an [in-memory picture](channels.md#pictures) and a text message already in the durable outbox. Each crosses a different boundary.

### When a tuner edit changes recording on Station

A trader wants to know whether a wider stop would have allowed a later exit. A recording that ends with the real sale cannot answer that. The saved minimum time after close (`min_tail_s`) takes effect at desktop startup. Creating Analytics or committing a new minimum schedules `station_min_tail_sync`. A busy connection keeps the latest request. Sending needs a Station status that reports support. Compare the acknowledged setting with the local one.

Raise the minimum from 60 to 120 seconds on an otherwise usable trade with 90 seconds of data after close.

* **Replay.** If more data can still be fetched, the trade now [waits for extension](research.md#coverage). With no possible extension the short recording can still qualify with a warning.
* **Recording.** Station takes the longest of the minimum, the recording margin and the model's 30 seconds. With a five-minute margin it still requests five minutes. With a one-minute margin the change extends the request to two. Only a change to that effective length invalidates the recording window for this setting.

### What arrives on another computer?

`Station::profile` and `reads_detects` decide at **process startup**. Reload reapplies the running profile and detect choice to the new list. A failed read keeps the old set. Changing a file and successfully reloading it need not activate the desired streams.

| Demand at startup | Available streams |
|---|---|
| Reports only | Report replica, valuation, traces and tape recording. No regular market refresh on the primary client. A chat can show yesterday's result while there is no usable order list. |
| Configured bot with Control and no Mini App or agent | Account adds balances, orders, strategies and versions, telemetry and current prices. Controls alone need no detects. |
| Mini App with bot token or configured agent interface | Account plus detects. Figure firings arrive as detects, so this does not turn on chart-alert synchronization. |

Station maps the primary client to its own live catalog. The recorder picks a source separately. A full core on the same venue and DEX can supply markets requested elsewhere. Compact-only coverage depends on their catalogs. Disk reserve can evict tape. Compare [phone depth](channels.md#who-supplies-this-market) with retained [tape coverage](research.md#coverage).

* **Money.** Desktop and Station each catch up [reports](reports.md#recovery) from the core. Align filters, coverage, dates and valuation before comparing totals.
* **Pictures.** About a minute after startup the desktop can ask for traces of known closed trades with missing lines. Even a fresh empty core answer can justify a Station read. An empty Station answer supplies no replacement lines. Price import separately wakes open deal windows. Tape has an interval of its own.
* **Strategy versions.** After about 90 seconds, then every six hours or sooner on a list change. [Comparison and merge](strategies.md#when-two-observers-disagree) can change which version explains a trade without starting or applying it. Compare the core's own edit journal with observation time.

[Restoring the workspace](workspace.md#restore) can bring back a [tuner selection](research.md#coverage) before any underlying trades have arrived.
