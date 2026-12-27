# Is it the same core?

[Decision map](../DECISIONS.md) · [Workspace](workspace.md) → **Connection and process** → [Feed](runtime.md) · [Station](#station) · [Remote controls](channels.md)

Two services on one VPS can have the same IP and different ports. A renamed core can keep its history after it moves to another VPS. A new process can answer at the old address. Ask what has to stay together before choosing the key.

## Identity

| What follows the identity | How to check it |
|---|---|
| Saved connection, preferences and report history | [`merge` and `ensure_uids`](../../crates/moon-core/src/config/reconcile.rs) reconcile by durable UID. Unmatched settings cannot resurrect a deleted connection. An old ID can still matter to allocation. A [new editor row](../../crates/moon-ui-gpui/src/settings/connections/table.rs) can have a temporary ID and zero UID. Add a row in one window, finish a different connection in another, then edit the new live core. A matching temporary number is insufficient evidence of ownership. |
| Live client | [`reconcile`](../../crates/moon-core/src/session/lifecycle.rs) checks enabled rows and groups. [`conn_sig`](../../crates/moon-core/src/session/mod.rs) includes connection inputs, transport, feed choices and the parsed override. Renaming a live core can keep its connection. Changing a feed option on that same UID can replace it. |
| Trading process | Check the [lifecycle event](../../crates/moon-core/src/feed/live/mod.rs) and newly observed identity. A new receiver on the PC and a new process on the server are independent changes. Revisit queued actions, retained lines and update evidence separately. |
| Server load and update contention | The host may run both services. Compare the IP at observation or dispatch with the endpoint used to identify the individual service. |
| Station replica | UIDs are local to each installation. Translate them using the [station listing](#station) for this operation. |

## Save

[Settings](../../crates/moon-ui-gpui/src/settings/apply.rs) can show a draft while the toolbar still trades with committed values. A background save may already own the previous snapshot. Follow the wait, candidate validation, allocation of stable IDs, writes to disk, adoption into the live model, reconciliation of clients and publication to other windows. Reopen the editor and save twice to catch temporary IDs accidentally being allocated twice.

[Configuration persistence](../../crates/moon-core/src/config/mod.rs) has separate outcomes. Theme, order style and hotkeys can reach disk before the encrypted connections and their metadata. A failure after replacing the connection file can leave old metadata and already changed access. A failure to clear a completion marker can leave both files current. Check each file's generation and the running model. The marker carries no backup of the pair. Contrast the [window-layout journal](workspace.md#restore).

A separate chat binding can save connection data only when identities are already assigned and unique. It has no authority to replace pending edits in the settings window. An initial install also has [first-group exit defaults](../../crates/moon-core/src/config/mod.rs). Creating the first core with untouched defaults and editing exits before that first save can lead to different initial stops.

## Readiness

[Connected, Ready and ServerRestart](../../crates/moon-core/src/feed/live/mod.rs) are not interchangeable.

* On an initial connection, the feed still has to initialise. A transient reconnect after successful initialisation can reuse part of the previous state. Check whether initialisation had actually completed before the break. Requalification of the strategy set can require a fresh client.
* A process restart invalidates previous evidence of startup and installed version. A newly usable command channel still needs the relevant market, settings, balance, order or strategy data for each consumer. For an empty panel check whether its feed was subscribed, what the last snapshot covered and which process supplied it.
* [Shared prices](market.md#provider) can keep moving while the trading core is unreachable. The next question is whether [the command](orders.md#dispatch) belongs to the current ready interval. A rejected stale market action and a retained setting after the same outage can both be correct.

### Warnings

[Sampling](../../crates/moon-ui-gpui/src/backend/warnings.rs) tracks the route to the core and the core's delay to the exchange separately. A server CPU spike, a disconnected client, an exchange delay and a problem reported by a core have different owners. Compare two ports on one server, then move one of them. Per-core and per-address histories must survive the right transition.

**Two cores on one server drop in succession.** Both traded a moment ago. One is restarting for an update. The other loses its link while still waiting its turn. A queue slot can explain why the second core cannot accept another update. It cannot explain why that core disappeared. Trace the last Ready interval, the [update phase](../../crates/moon-core/src/session/core_update/model.rs) at disconnection and the [session's decision](../../crates/moon-core/src/session/lifecycle.rs) to the sample. Check which facts actually reach the warning engine on the version in use. A sampler seeing only Ready followed by Disconnected can count a planned restart as a loss.

The episode for lost connectivity is keyed by **server address**. A second loss on that address can therefore join an existing episode. [Quiet mode](../../crates/moon-ui-gpui/src/backend/quiet.rs) can also suppress its sound. Count affected connections from the sessions, not the number of sounds or markers.

The [warning engine](../../crates/moon-ui-gpui/src/backend/core_warn.rs) can close an episode before a complete time window around its start is available. The [writer](../../crates/moon-ui-gpui/src/backend/warn_slices.rs) can fill in later samples. A long episode may already cover the window at close. On [hover](../../crates/moon-ui-gpui/src/panels/chart/warn.rs), distinguish the marker's lifetime from availability of recent measurements and [persisted series](../../crates/moon-ui-gpui/src/backend/core_warn/store.rs). The card can use recent measurements even after the episode closes, then fall back to saved samples when the ring can no longer supply them. A marker without its graph need not indicate that the alert failed to fire.

## Updates and moves

**Update several cores.** [Eligibility and dispatch](../../crates/moon-core/src/session/core_update.rs) require a live target, usable version and address, and no outstanding attempt for the core. Two ports at one IP queue behind one another. A different IP can progress independently. Check the address again when the lane runs. A stalled lane and an empty lane have different implications for the next core.

After a reconnect, first check whether the old attempt is still preparing its package. Compare the target, the core's evidence of a prepared package and [`verified_outcome`](../../crates/moon-core/src/session/core_update/model.rs). A named build can keep its number. When the suffix is reported, a restart and a matching suffix distinguish it from an unchanged installation. Missing suffix support and an explicitly empty suffix are different inputs. The [session](../../crates/moon-core/src/session/commands.rs) sends the same release request for `Release` and `ReleaseVersion(776)`. Only the second retains a required number in the queue. If the core goes from 775 to 777, `Release` succeeds and the request for 776 reports `WrongRelease`.

**Which machine needs the download?** For a fresh VPS, the [wizard](../../crates/moon-ui-gpui/src/backend/core_new/worker.rs) gives the [remote installer](../../crates/moon-remote/src/core_new.rs) a URL. The [script on the VPS](../../crates/moon-remote/remote/moonbot-move.sh) fetches the package. [Local Linux](../../crates/moon-core/src/local_core/sys_linux.rs) runs that same script on the PC. [Local Windows](../../crates/moon-core/src/local_core/sys.rs) downloads on the PC and checks the installer signature before running it. A successful browser download on the desktop tells you little about the first route. Updating a running core follows a fourth path. The [feed](../../crates/moon-core/src/feed/live/commands.rs) sends a version request over the existing connection.

**Install or change access.** [`core_new_event`](../../crates/moon-ui-gpui/src/backend/core_new.rs) ties the new installation to the correct endpoint and saved connection. A running service can still be unreachable from this PC. During a [key change](../../crates/moon-ui-gpui/src/backend/key_change.rs) follow which candidate actually reached Ready. Starting up with an accepted candidate differs from losing contact. An unsaved confirmed result needs a persistence retry. A station using that connection still has its own copy.

**Move with history.** Track one row across the [plan](../../crates/moon-remote/src/core_move/plan.rs), [move worker](../../crates/moon-ui-gpui/src/backend/core_move/worker.rs) and [report copy](../../crates/moon-core/src/core_move/report_db.rs). A row is open at 12:01. It closes and another appears at 12:03. The old service stops at 12:05. Find when the file was built and what the replica had committed by then. The archive can already be built when installation starts. A later refresh of strategies before stopping the source does not refresh this report. A file prepared at 12:01 cannot include subsequent changes merely because it was uploaded later. A writer flush cannot recover a page the terminal never received.

**What does OldStopped establish?** [`request_stop`](../../crates/moon-core/src/core_move/old_core.rs) can observe a connection lost after the shutdown request. `NotReached` means it could not make that request. In the path that uses an earlier reply as evidence, three silent probes can also allow the wizard to proceed. They test transport, not the state of the service on the old host. Follow `stop_old` to see which evidence the caller requires. A service check, recent contact and a human confirmation are different evidence. Starting the destination while the old core still trades can leave two writers on one account. Before retrying, distinguish a failed upload from a running destination followed by a failed [local address switch](../../crates/moon-ui-gpui/src/backend/core_move.rs). Reinstalling in the latter case can overwrite newer data. A saved local override still needs the correct station routing.

## Station

Suppose local core 4 is station core 19. Another local connection may legitimately be numbered 19.

* The [comparison](../../crates/moon-ui-gpui/src/backend/station/cores_sync.rs) uses active, non-synthetic, keyed rows. Group activation matters to local sessions. `trace_cores` can still use a disabled row to locate history. A disabled group, a disabled row and a deleted connection thus affect different readers.
* [`observe_bot`](../../crates/moon-ui-gpui/src/backend/station.rs) preserves a prior listing through a missing poll result. No listing yet, a peer without listing support and a supported empty list are three states. Only the explicitly unsupported case permits the older same-number fallback in `trace_uid`.
* Matching a row for a proposed update and translating a UID for permissions have different standards. An override may be local only. A unique connection match can help propose a corrected route. [`station_uid_for`](../../crates/moon-ui-gpui/src/backend/station/cores_sync.rs) needs an unambiguous address on both sides. Add a duplicate local endpoint and check both operations again.
* One difference can mean an addition **or** a station-only row. Bulk upsert leaves the latter alone. [The job](../../crates/moon-ui-gpui/src/backend/station/job.rs) rereads the listing before applying a selection. Already applied on the same destination can be skipped. A changed update target invalidates the selection. A fresh addition may get a newly allocated number. [Removal](../../crates/moon-ui-gpui/src/settings/telegram/station_cores.rs) rechecks the current UID, address and name on confirmation and requires another core to remain on the station.

The [station profile](../../crates/moon-station/src/cores.rs) controls which streams exist. Reports can serve history without order control. Control can require Account yet still omit detects. Mini App or agent reads can require more. A [configuration reload](../../crates/moon-station/src/main.rs) reconciles the core list using the running profile and detect choice. A changed Telegram or MCP configuration can require a restart before those feeds change. [Lines](../../crates/moon-ui-gpui/src/backend/station/pull.rs), [prices](../../crates/moon-ui-gpui/src/backend/station/prices_pull.rs) and [strategy history](../../crates/moon-ui-gpui/src/backend/station/strategies_sync.rs) have separate catch-up paths. Receiving one of them says nothing about the completeness of the others or what is running on a core.
