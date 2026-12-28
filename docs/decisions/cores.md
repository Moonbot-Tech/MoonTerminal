# Is it the same core?

[Decision map](../DECISIONS.md) · [Workspace](workspace.md) → **Connection and process** → [Feed](runtime.md) · [Station](#station) · [Remote controls](channels.md)

[Address](#which-address-changes) · [Save](#save) · [Reconnect](#what-came-back) · [Balances](#one-wallet-two-connections) · [Start](#what-did-start-start) · [Warnings](#warnings) · [Updates](#updating-three-cores) · [Move](#move-with-history) · [Station IDs](#which-server-and-which-listing)

A trader has two bots at A:5000 and A:5001. They may share a VPS and even an exchange account, use different outbound IPs and each keep its own trades. The trader wants to move the second one to B:5001. Which histories should follow it, which readings must start again, and where will the next command go?

## Identity

| What must stay together | What changes the answer |
|---|---|
| Saved connection, preferences and [report history](reports.md#identity) | A permanent UID becomes the session ID on save. Reordering changes traversal and can break ties between equivalent [price providers](market.md#provider). Rename or move between enabled groups and the session can keep running. Changing the supplier of prices leaves execution and history with the original core. |
| This terminal's live client | `reconcile` requires both the row and its group enabled. Disabling either drops the receiver, model and market requests here. The VPS service, exchange orders and report files remain. A display filter can hide a row while the session is still receiving data. |
| A new receiver for the same UID | `conn_sig` includes the connection key, transport, feed options and parsed override. A different subscription can replace the client, whitespace around the same target need not. `begin_connection_attempt` clears the old endpoint, system counters, Problems, startup evidence, expiry and quota. Account and settings values may still be present with stale status. |
| The process that received a command | A service restart can replace the process behind the same endpoint without replacing the PC client. An address edit can replace the client without stopping either service. Follow the [lifecycle](#readiness) before reusing a command, a line or evidence of an installed build. |
| Server load and update contention | Compare the resolved IP at observation or dispatch. Two ports share this scope even though each port identifies a different service. [Station](#station) has its own connections and UID allocation. |

### Which address changes?

`CoreTarget` combines host and port independently. With A:5000 in the key, `:5001` gives A:5001 and `B` gives B:5000. A readable key with no host defaults to localhost, a missing or zero key port to 3000. An override cannot repair an unreadable key. Resolution favours IPv4. With only IPv4 answers the client can still dial the name, while the selected IP groups the server until another feed attempt. A local tunnel can coexist with a direct station route because only `endpoint_to_station` exports the override.

Server commands travel through a separate administrator connection. The service is located by its MoonProto port. For a stopped installation check the candidate directory, unit and port evidence. A reachable host alone cannot choose between two installations. The command gate allows logs and service control without `mb`. Application status, login retry and exchange changes need it.

* Editing the connection sends future traffic elsewhere. Stopping the selected service affects **every** client. A worker generation and its target guard returned events. Even discarding an old response cannot recall an instruction the service has already received. Recheck the target when a confirmation was open or a command was waiting during the move.
* Changing the service port keeps the host this PC can reach. Verify the port on the service, permission to reach it and the saved address separately. If only access failed, repeating a port change would move the target again. Switching exchanges instead brings new connection parameters back to the same row.
* Changing egress changes the route **from the core to the exchange**. A running service restarts to use it. A stopped one takes it on its next start. The administrator address need not change.

## Save

Settings may show an invalid key in an edit while the saved connection still has a green dot. A previous snapshot may already be writing. Follow the wait for that writer, password preparation, pending key replacement, validation and UID allocation, then disk writes, adoption into the live model, client reconciliation and [publication to other windows](workspace.md#restore). A changed theme can already be visible while the toolbar still trades with committed amounts.

`merge` starts from encrypted connections. Leftover metadata cannot resurrect a deleted row, but its UID, the stored counter, existing connections and the supplied floor all constrain the next ID. A connection without matching properties can return enabled in a default group. A new editor row can have ID 9 and UID zero while a different window finishes creating live UID 9. A per-core size or default alert strategy written by number alone could reach the wrong draft. After `ensure_uids` and a successful save, the editor needs the normalized IDs too. Save twice to distinguish retention from a second allocation.

| Last completed write | What to inspect on restart |
|---|---|
| Theme, order style or hotkeys | These have separate files and can already be newer than the running configuration. |
| `servers.enc` only | New connections and password can be on disk with old `settings.toml`. The incomplete-write marker holds back copying the pair. It contains no rollback data. Compare the [window-layout journal](workspace.md#restore). |
| Both files, marker removal failed | The pair can be current even though the ordinary save returned an error and the editor did not adopt it. Repeating a password change on the assumption that nothing was written can lose access. |
| Chat binding alone | `save_telegram` needs a usable pair and assigned, unique IDs. It writes the encrypted file only. Check pending edits before replacing a draft from disk. A local save leaves [station permissions](channels.md#ownership) to a separate job. |

A first installation has another boundary. With no connections, `write_newcomer_exit` leaves initialization pending. Once one exists, only the first core's group gets the newcomer exits and only over untouched defaults. Editing exits before that save can therefore change the [next trade's stop](orders.md#who-sets-the-exit).

### Whose edit reaches the core?

Two queues share a target. The short path orders changes to [the next entry](orders.md#dispatch), lists and orders. The full settings writer waits for that path, overlays touched sections on the available complete snapshot and sends the **whole** configuration. It checks the affected fields and requested favourite markets. An unrelated change can coexist with a successful echo. A mismatching echo, silence and exhausted attempts mean different things. Reconnect preparation resets the wait and budgets while retaining queued edits. A known process or market change discards them. Check automation separately when the connection is lost.

Suppose one client turns off order marking for the watchdog. Before the second receives that change, it stars a market. Its full packet can put the old marking permission back and still get a correct favourite echo. With ordinary Binance Futures marking, the next entry can become eligible for [watchdog cancellation](exits.md#scope). An order already on the exchange keeps its old ID. Checking the star alone misses the effect. Working settings can also enable automatic start, detection and strategy startup after reboot and turn off remembering the old run state. A full import has its own apply and save path.

Expert settings keep an unsaved change while each adjacent selection overlaps. Start with `CancelBuysOnExit` off on A and B. Tick it on A.

* Select B directly and the edit is dropped.
* Select A+B, then B. The edit survives both changes. OK can send it only to B if B's data is fresh. On B's graceful shutdown even manual entries can be cancelled and delayed entries omitted from recovery. Quitting MoonTerminal alone leaves the remote core running.

The [compact editor](workspace.md#import-and-edit) can already have sent changes before OK. For an edit held open across a focus change, compare the core and process at opening and sending, then the newer fields the trader did not touch. Isolated and cross leverage belong to one choice. Telegram notifications can change independently. For two quick blacklist edits, distinguish the last locally sent text from a newer publication by another client. Hiding a removed temporary ban immediately and confirming a new ban from the core answer different questions.

## Readiness

Startup spreads active connections over 0–1.5 seconds. A single core starts immediately. An address may appear before any reply. A temporary name lookup failure can recover on retry. An unreadable key or malformed override needs correction. `diagnose` distinguishes local bind failure, silence, a stalled initialization step and an explicit refusal. Bytes received alone establish very little about the account.

`Connected`, `Ready` and `ServerRestart` answer different questions. At first connection the SDK publishes initial state and buffered events before Ready. The terminal starts with an empty initial strategy set. Once ready it requests licence, working settings, position mode, balances and, where subscribed, chart alerts. [Report catch-up](reports.md#recovery) has its own completion point. Assets can still be empty and strategy state unknown while a command channel is usable.

`SessionManager::drain` brings per-core messages into the model read by panels, Telegram and agents. A live chart also reads market data on demand. The order publication gate allows 250 ms for table updates and 50 ms for desktop lines. When both are due the table suffices. While a batch awaits collection, outstanding work and event rows are retained. The latest state can preserve a short-lived final row after removal without preserving every intervening move. See [feed and frame timing](runtime.md#feed).

### What came back?

Leaving Ready advances `conn_epoch` once and invalidates previous run confirmations. Freshness separates a missing first balance, unavailable valuation, stale data and a current figure. A full keyboard layout and a sequence of detects need different evidence after a break. A summary cannot establish a new key mapping. A recreated ring can have the same batch revision as its predecessor while the next detect has a new event number.

| Observation | What can be reused |
|---|---|
| Same process after a network break | Only after completed initialization can `Connected { fresh: false }` restore Ready directly. Previously seen runtime and trading states may be republished independently from the client snapshot. Settings, balances and open report rows are requested again. Station can recreate the client for a complete strategy snapshot. |
| New process at the same address | The SDK detects a changed application token. `ServerRestart` forgets old run state, settings queues and update progress. `RestartIdentity` withholds the old version pending fresh identity. Confirmation of the same market allows the client to continue. After 120 seconds without confirmation it can request replacement. |
| Different market | The SDK compares exchange, base currency, DEX and Predict mode. The account is a separate identity. `MarketChanged` retires old market commands and triggers reinitialization and client replacement. A 64-entry switch log gives each window a cursor so even pinned, numbered and detached charts can close. The old price may now have the wrong unit. |
| Sudden catalog growth on an older core | At least 20 added names covering at least a quarter of the resulting catalog justify checking identity. Growth alone does not close charts. Compact whitelist expansion can do this routinely, so it bypasses that test. Automatic replacement requests for one UID are spaced at least a minute apart. |

### One wallet, two connections

Two Binance Futures cores each report the same long of 2. A merged [screener row](market.md#provider) may show 4. Assets totals use account identity and wallet scope. Auto takes one available/total pair per shared USD wallet, or one per currency for separate wallets. Without a common account key it leaves rows separate. With a key but unknown mode the largest usable reading can win even when stale. Separate counts a row independently, Exclude leaves it out.

**Outside trading** asks which wallets no known core uses. With only a futures core, 100 USDT on Binance spot can count in full even if 70 is held in orders and only 30 can be transferred. Add a spot core for this account and compare three actions at the same low display threshold.

1. Hide the ready spot row. Wallet usage still includes it even with strategies stopped.
2. Disable the connection and keep it listed. An unidentified account that might use this wallet prevents attributing those 100 to idle funds.
3. Delete the connection. The 100 can reappear while that spot bot still trades on the VPS. On Bybit the same field names would mislead. Spot denotes Unified Trading for both markets and Futures denotes Funding.

A balance digest compares two copies. A mismatch can bring the core's current memory. If the core missed an exchange update both copies may agree and be old. Explicit refresh additionally schedules a later exchange read, so the first full answer need not include it. Account reconciliation coalesces status or filled-quantity changes. A price-only move need not schedule another read. A full balance snapshot satisfies one request, a spot wallet answer the other. The respective minimum attempt intervals are 3 and 10 seconds. Neither is a fixed exchange polling rate.

Transfer timestamps record arrival per wallet list. A failed spot lookup can leave the core resending its previous list with a recent arrival time here. Check the amount actually available to [sell or transfer](exits.md#the-account-view).

### What did Start start?

Bot started, automatic detection and strategy trading are independent. A running bot can be in manual mode. Two requests to turn detection on ask for the same value. The group Trading button goes through Start checked or Stop strategies. Neither starts a system service.

**Only A is visible, only B receives Start.** A trades, B has stopped strategies but a display filter hides it, C is offline. The A row offers Stop. The header sees the enabled fleet before display filtering and offers Start on mixed state. Dispatch skips C and confirmed-running A. A reachable core with stale or unknown state can still need the command. Sent counts local queue acceptances.

The core applies check changes, echoes and broadcasts them, then starts the checked set or stops strategies. A request receipt and [which strategies actually run](strategies.md#checked-running-and-allowed-to-trade) are separate evidence. Stop does not certify closed positions. Conversely, selling from Assets can restart a stopped bot and clear automatic suspensions before the sale result. A still-active strategy suspended by a delta limit may enter on another market. A stopped strategy has no such remaining activity.

Pending UI lasts up to 5 seconds, ending earlier on matching state or a new applicable trading receipt. Later state still updates the display. Feed admission tests readiness, enqueue time against the current Ready interval and the 15-second limit for one-off actions. A stale combined strategy command can retain the check edits alone. An [alert change](market.md#alerts) has its own contract. None of these clocks recalls a delivered request.

Core restart is a process command. Refusal is matched by request UID. Completion uses a changed connection epoch plus Ready for both connection and startup within ten minutes **from send**. That observation is weaker than independent evidence of a changed process.

### Warnings

Sampling takes the last available state when the wall-clock second advances. A short loss can fall between samples. Moving the clock back can stop new evaluations until it passes its previous reading. Keep calendar time for comparison with a log distinct from elapsed time for delays, sample placement, deferred writes and timers. A corrected clock can put a perfectly real chart marker outside the visible interval.

| Observation | Which evidence matters |
|---|---|
| A:5000 is red but A:5001 answers | One previously Ready core at that IP can trigger a loss warning. Count time since loss even while reconnecting, allowing for planned restarts. A second loss at the same IP can join the episode. Count connections from sessions. Sound is per newly opened warning kind per pass, subject to quiet mode. |
| One delay rises | `round_trip_ms` measures terminal ↔ core. `order_api_latency_ms` measures core → exchange. Each compares with the older part of its own rolling window. Colour changes before a sustained critical run produces a warning. Missing data can break that run. After a sustained 10 → 40 ms increase, normal colour can mean the baseline caught up to 40. Compare absolute numbers and the IP before and after a move. |
| System CPU, process memory, key or quota warning | For an IP take the maximum of the averaged system CPU readings, then test duration. For memory compare an individual core with its window minimum. Remaining quota and days to expiry have separate thresholds. A recent countdown, a local date without a known offset and a signed absolute expiry are different inputs to key status. A retained Compact choice says nothing about a fresh CPU or latency measurement. |
| A row in Problems | The core reports it. Refresh, clear and test operate on that source. Network problem sound compares newly confirmed kinds after initial loading and throttles per core for five seconds. Clearing Problems cannot close an independent local episode. [Telegram](channels.md#ownership) times outages independently too. |

**Two services disappear during one update.** A:5000 is restarting, A:5001 was only waiting for its turn. A busy update lane cannot explain loss of the second core. Compare the last Ready interval, actual dispatch, response and phase at disconnection. A sampler with only Ready followed by Disconnected can count a planned restart as a loss. A grace period that covers every queued core would hide the opposite case.

For a change to this alarm, distinguish a request from a transition. Sending Compact when already in that mode needs no restart. A successful reply to a currency change can mean the currency already matched. An actual change can drop the connection before any reply. An explicit refusal or a timeout while still connected leaves no reason to excuse the **next** loss. If the link fails during the unanswered request the two causes are indistinguishable from that event alone. The ten-minute restart completion budget belongs to an explicit restart. Reusing it for a Compact request could hide the very outage the trader wants to hear about.

For Compact or a market switch, the first 30 seconds answer **did the link drop in time to belong to this switch?** A timely drop buys a separate recovery interval. Compact can require 180 seconds for service startup. A market change allows 65 seconds for the one-minute client replacement throttle and the five-second loss delay. A service restart instead counts 180 seconds from its actual call. An earlier outage cannot borrow that time.

**Where did the graph go?** Opening fixes the start and membership. A threshold episode can end when its input disappears. Only closures from this tick reach the writer. Disabling the axis during an episode or an unavailable store can leave no persisted entry. A history read depends on the sets of UIDs and IPs plus store revision. Reordering alone preserves the scope, moving the same UIDs to new IPs changes it. A late answer for an old scope is disposable. A current error permits retry, a successful empty result clears the old rows.

A short episode can close before the series around its start is complete. The writer can fill in later samples. A long episode may already span the window. Hover can use recent measurements even after close, then fall back to persisted series once the ring rolls past. Marker lifetime, sound and graph availability can all differ.

**A five-second outage or an hour of slow service?** The warning engine uses elapsed time to sample and close episodes, retaining a wall-clock start for display. After Ready, sustained reconnecting can open an outage after five seconds. Losses on two IPs can open two episodes but share the five-second sound limit. Disconnected CPU, memory and latency need fresh samples.

For a persistent slowdown the reference stays fixed for an hour from the first yellow or red sample. A short reconnect breaks the red streak but can preserve the reference. A new IP resets both. Once the hour elapses, fresh samples can make 40 ms look normal. Keep signed expiry separate from a relative duration. The mirrored expiry correction belongs to Bybit, and a legacy local date cannot establish an absolute expiry. Exhausted quota can light the tab even with plenty of days left. The phone uses the same connection diagnosis.

## Updates and moves

### Updating three cores

Eligibility and dispatch require a session, Ready, a usable version and address, and no outstanding attempt for that core. A:5000 and A:5001 queue behind one another. B:5000 can progress independently. On dispatch `pop_ready_lanes` checks the IP again and can move the wait to another lane. For a selected release it rechecks that the requested number is newer and agrees with any reported prepared package. Zero means no package ready. Two offers with the same build name can still represent different versions and memberships.

1. The feed sends a version request over the live connection. Addressed updates (7.73 N6 onward) have a request UID, stages and a reply to the initiating client. A legacy result can be broadcast to other terminals. Manual installation and automatic updates have different rules about waiting for exits.
2. A download acknowledgement or a dropped connection leaves the outcome open. If the same request is still downloading or preparing after reconnect, keep its original clock. Once connection and startup are ready and the version is known, `verified_outcome` uses the target. A named build reporting a suffix needs both restart evidence and the matching suffix, even if the number changed. The same number can succeed. Missing suffix support falls back to number and restart evidence. An explicitly empty suffix is a report.
3. The session sends the same release request for `Release` and `ReleaseVersion(776)`. Only the second keeps a required number in the queue. From 775 to 777 the first succeeds and the second reports `WrongRelease`. An ordinary release returning unchanged can simply be `Unchanged`.
4. Explicit refusal frees the lane. Silence before disconnect is bounded by three minutes, observed addressed work and return by fifteen minutes **from send**. An unavailable core at the front gets its three minutes from detection there. Time spent behind another core does not consume that allowance. A timeout can stall the IP. Releasing its neighbour and retrying the first command are separate actions. A wall-clock adjustment can shift these waits. A graceful terminal exit recording `Abandoned` does nothing to stop installation on the VPS.

Elapsed time controls lane deadlines and recorded durations. Two deployments with one name can still have different targets. The confirmation shows the highest offered version, the fleet page keeps per-version choices. Terminal discovery after a network loss gets another chance in 15–20 minutes. Server refusals and rate limits keep their own waits. Station shutdown can leave an unfinished release check without waiting for the network. Installation is a separate operation.

### Which machine changes?

| Operation | Owner and completion |
|---|---|
| Fresh installation or restore from an archive | The wizard passes a URL to the remote installer. The VPS script downloads it there. Local Linux runs that script locally. Local Windows downloads and verifies the installer signature on the PC and talks to the installed service over its local channel. A browser download on the PC tests only one network path. |
| Terminal release | Discovery runs at startup and in 15-minute windows subject to retry and server limits. Fewer than 100 first-page results suffice. A full page can need page two or its valid cache, even if a newer tag is already visible. The second can contain a higher or equivalent version. The replacement helper waits for the old process to exit and for separate startup and health signals after swapping the file. Windows and Linux can restore the backup on failure. Restoration, delivery of a warning to a window and cleanup are separate results. |
| Station release | Automatic selection respects the newest known controlling terminal. Without a reported terminal version that ceiling is absent. A manual request has its own path. Checking available releases and installing a selected one have different shutdown obligations. |
| Linux packages | The unit of work is the **host**. Where MoonBot already manages packages the station leaves them to it. A station request carries the revision the user saw and may lead to reboot. A command sent through one core can involve running services absent from this terminal. |

For host maintenance, follow a manual hook cancelled unfilled while entries are being cleared. Aborting preparation and restoring Start in the same process does not replay an entry set aside for backup. After a real restart with a saved hook, no recovered trade and suitable market, strategy and funds, it can be placed again. At 5% below a new reference of 80 the price is 76, replacing 95 from 100. An ordinary cancelled limit order has no such recalculation. `CancelBuysOnExit` can prevent the hook from being written for recovery.

### Installation, local services and keys

An archive initializes the destination. It does not transfer control of a live source. `core_new_event` reuses a connection only when both key and host/port match. Copying the same key to a neighbouring port can create a separate row. The wizard saves the row first, checks exchange readiness and a listening MoonProto endpoint, then waits for Ready **on that UID**. A service already running can remain unreachable from this PC.

Local service discovery associates a local address and port with an installed service. An ordinary bot running nearby does not qualify. Windows discovers services at startup. Linux can also start a service reached by an enabled row in an enabled group. Two local rows may lead to that same service. Check both startup paths after a move, including reopening the terminal with the other row still active. Windows can ask a connected core to restart over MoonProto and use a local channel otherwise. Linux uses the service. Closing the last window with a running local core and a visible tray icon can leave the sessions alive in the tray. Quitting there ends the client. The service lives independently.

Key replacement saves the confirmed and proposed keys before requesting a change. If the old connection remains Ready for 30 seconds, keep the old key. On loss try the replacement, then alternate after waits of 40 seconds initially and 120 later. An accepted key still starting up gets time. Ready selects only the key being dialled. An unresolved pair survives a restart and waits while the row is disabled. `Unsaved` means retry persistence of a known result. Sending it to Station is a separate operation.

### Move with history

**At 12:01 row 82 is open. At 12:03 it closes and row 83 appears. At 12:05 the source stops.** Which rows will the new core have?

| Boundary | Evidence in this path |
|---|---|
| Prepare | `Plan::build` obtains settings, settles the exchange and can already build the report database from one local UID. The worker installs that archive before asking the old core to stop. A copy made at 12:01 cannot contain either later change. Refreshing the strategy set before requesting shutdown does not refresh the report. |
| Stop | An active exit can prevent shutdown even in emulation. A real resting entry and a delayed instruction have different risks. The latter belongs to the old core. The former can fill while neither process can place a take or enforce a virtual stop. Check `CancelBuysOnExit` and the recovery file separately. Before a current order snapshot an empty count is inconclusive. |
| Wait or retry | `request_stop` waits up to 45 seconds for loss after sending, then checks silence with three probes of up to 30 seconds, 10 seconds apart. `NotReached` means it could not make that request. `stop_old` can still accept silence after an earlier successful contact. After refusal, retry requests shutdown again. Waiting for manual stop can instead proceed on later silence. |
| Start | `OldStopped` is a wizard decision. A network outage can satisfy a silence test while the old core trades. The worker records a start attempt before knowing its outcome. Check actual service state and login before inferring that a lost reply means no start. Strategy delivery follows startup. An archive file alone cannot establish that the latest set was read or applied. |
| Redirect | On a reported start the backend handles local autostart and `core_move_switch` saves the new override under the previous UID with station forwarding enabled, updates open settings and reconciles sessions. Only then does it schedule station follow-up. Local write failure can leave a running destination and the old address on the PC. Repair the address before considering another installation. |

#### During a move with a final report copy

The destination can be staged **without** the terminal's report, and the old strategies are read again on stop or retry. The final copy from the replica can capture only report changes received and committed by then. Choose between an archive with its own database and a rebuild from the replica. For the latter, compare the report subscription, completed first sync, same client and connection epoch through the stop request, expected loss and writer completion. Read rows including hidden and open ones, database epoch and counter consistently after stopping and before first use. A writer flush cannot recover an unseen page. Matching counts and last number on the stopped source cannot even distinguish row 82 open from row 82 closed. Open rows, unknown epoch, a gap or a conflicting source summary require checking the source. A command-line copy without the live subscription has no such continuity evidence.

**Which source can trade after reboot?** Where the service was known before shutdown, check it immediately after disconnection. Allow up to 45 seconds for its final writes and verify the same installation is stopped and the port is free. Recheck before starting the destination. Disable the old autostart and check the second local row too. On Linux the local launcher checks service autostart before starting a core for an enabled connection.

**What does silence establish?** Without service evidence, contact immediately before a sent request followed by loss is stronger than an earlier poll, but still admits coincident network failure. If the link was already down, the trader must establish which process owns the account. Starting both can create two writers. In the absence of service evidence, the timed probes above still apply. A renewed response after transfer blocks the start. A CLI recovery that lacks the separately transferred history needs the last database or an explicit choice to proceed without it.

The application owns the move. Closing the wizard leaves the job running. Explicit cancellation leaves both copies and stops subsequent actions. It cannot retract a delivered shutdown or strategy write. After leaving the program, inspect both installations, autostart, current orders, latest database and strategies. Starting a prepared installation cannot fetch a missing report from a stopped source. Sending an old copy over an already running destination can erase newer history. Separate retrying the start, replacing strategies, finishing temporary recovery settings, saving the local address and bringing the phone back onto the correct route.

A lost launch reply calls for inspecting the destination. Start only if stopped. Retry confirmation belongs immediately before a new start or strategy replacement. A ZIP with no independently read strategy set needs manual checking. A cleanup error for `KeepOrdersAfterCrash` can coexist with a successful start. A failed local address save can be retried by itself. The station can still be on its old route.

## Station

Station connects to its cores even when the home computer is off. The terminal sends administration jobs to a helper. A reachable helper, a running station, its connection to a core and the core's exchange login each need their own evidence.

### Which server and which listing?

A saved administrator login can serve both station work and core commands. Removing the station software and forgetting that server have different consequences for future access. If a host identity changes, match the confirmed fingerprint to the server actually shown. A station administrator and a login for another installation can share a machine. A delayed login reply belongs to the window that requested it, even if another wizard now awaits exchange keys. A failed read of saved hosts cannot establish that no station owns the bot. Removing Station keeps the verified server login for core administration. Forgetting the server removes that local association too. Check the live backend, the draft's original target and the current saved record before sending.

Program presence, helper version, installed binary capabilities and verification of a download are different observations. Check helper selection before assuming support for an override, or inferring that missing optional status warrants replacing a newer helper. Concurrent commands sharing one connection still need distinct replies and upload files. On a shared VPS, changing firewall policy during setup can affect neighbouring listeners, even a staged service still waiting to start.

The terminal-config probe can read a local configuration in builds explicitly supporting it. That is a different job from synchronising the live list. The Station window compares with the actual server before pushing. The command-line path does not augment the list from a local file. A manual archive move still has its own recovery path.

Suppose local core 4 is station core 19. Another local connection may legitimately be numbered 19.

* Comparison uses active, non-synthetic, keyed rows. Local sessions also need an active group. `trace_cores` can still find a disabled row. Disabling a group, disabling a row and deleting it therefore have different effects on history recovery.
* `observe_bot` retains a previous listing and UID floor across a missing poll result. No listing yet, a peer explicitly lacking listing support and a supported empty list are three states. Only the second permits same-number fallback in `trace_uid`. A supported empty list still needs comparison with local connections. Clear obsolete comparison rows when a listing goes away. Counts feed navigation and the overview, and a pending removal can consult those rows even while the table is hidden.
* Reserve address matches first. When overrides are supported, a unique matching connection fingerprint on both sides can identify a remaining endpoint edit. Local-only overrides and older peers use the address in the key. Permissions, groups and strategy archives use `station_uid_for`, which requires an unambiguous **address** on both sides. Add a duplicate local endpoint. The table can still propose a match while granting access by that match would be ambiguous.

### What can change during a write?

1. Bulk upsert adds and updates. A difference can be a station-only row which bulk leaves alone. Removal rechecks UID, address, name and ownership and requires another core to remain. The job rereads the listing. A change already made on the same destination can be skipped. A changed update target invalidates the selection. A fresh addition may take a new number.
2. Allocate above known history. Suppose only 8 and 9 remain but the replica still knows retired UID 10. Replacing the database before preserving that high-water mark can hide 10 from the allocator. Restoring the configuration alone may restore only 9. Distinguish a database not yet available from a read failure that disables allocation. Reusing 10 could attach unrelated trades. Database recovery preserves the floor under exclusive access before moving the originals. A saved listing ending at 9 cannot substitute for the 10 in `station-core-uid.txt`.
3. A preliminary merge can reject an invalid plan and identify a failing remote file. `write_cores` merges again against the file being replaced, checks for competing writes, then writes credentials separately. Failure on a later key can leave earlier writes in place. Undoing additions requires a previous file and no intervening foreign change. There is no previous file on first install. An unreachable station can postpone cleanup until the next push.
4. After a move, automatic follow-up updates an identified row with `add: false`. Change both key and address and the match may disappear. An older station can accept a new key while still dialling its embedded address. With an explicit override, unknown support can block the write before dispatch. An explicit rejection must stay visible in the move result. Verify the actual route and new trades before trusting a phone using that station.

A background read and an operator command can share a queue. Match the displayed result to the action actually accepted. A status read triggered by an automatic tape write is poor evidence for retrying an unrelated failed time-zone write. Letting both failures trigger each other can generate traffic indefinitely. A catch-up scheduled before a target exists is different from an attempted read on an unreachable target.

### Can renaming A change a pending stop on B?

Compare a local rename with **pushing the changed name** to Station. An unchanged listing can skip the write. A real upsert or address follow-up calls `restart_and_report`. The service helper implements that start by restarting the entire station. Changing a tape window through reload keeps the process.

Suppose a phone limit on B is waiting to [pin SL at the fill](exits.md#matching-a-later-stop-to-one-order). Restarting Station recreates the bot state, including its in-memory stop waits and [tap receipts](channels.md#the-order-was-sent-and-the-answer-was-lost). The bid can stay on the exchange. If it fills later, the core can apply the settings it has then, without the pin requested by the trader. Contrast an SL already accepted by B and a restart of only the Telegram transport.

### What arrives on another computer?

The startup profile selects streams. Reports keeps a replica, valuations, traces and tape recording without regular market refresh on the main client. Account adds balances, orders, strategies and versions, core measurements and current prices. A configured bot with controls can require Account without detects. Mini App with an active bot or configured agent reads also request detects. Reload reconciles the list with the **running** profile and detect choice. Changed Telegram or MCP configuration can require a restart before those feeds change.

Station maps each core to itself for its live catalog. The tape recorder chooses a source separately. Within one venue and DEX a full core can feed markets requested elsewhere. With only Compact cores, coverage depends on their catalogs. Disk reserve can evict older tape. Compare the [phone order book](channels.md#phone-chart) with the historical segment actually retained.

* Desktop and station each catch up [reports](reports.md#recovery) from the core. Compare filters, coverage, revisions and valuation before comparing totals.
* Trace recovery starts about a minute after startup for known closed trades. A fresh empty core answer can still justify looking in the station archive. It need not erase existing lines. Price import is separate and wakes open trade windows. A tape request covers a specific interval. A result can be present without its picture.
* Strategy history travels both ways after about 90 seconds, then every six hours or sooner on a list change. Content can identify the same revision observed at different times. Merging keeps the earlier observation. It neither starts a strategy nor replaces the live set. Compare entry time, report arrival and first observation with the core's separate change journal before associating a revision with a trade.

[Restoring the workspace](workspace.md#restore) may bring back a [tuner selection](research.md#coverage) before any of its underlying trades have arrived.
