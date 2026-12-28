# Which process answered the trader?

[Decision map](../DECISIONS.md) · [Station](cores.md#station) → **Delivery or control** → [Orders](orders.md) · [Report](reports.md) · [Market](market.md)

[Handover](#moving-the-bot-and-bringing-it-back) · [Delivery](#which-event-starts-the-clock) · [Pictures](#pictures) · [Panic](#one-panic-label-three-targets) · [Gestures](#dragging-and-tapping-at-the-same-price) · [Lost reply](#the-order-was-sent-and-the-answer-was-lost) · [Agent](#agent-requests)

A trader gets yesterday's report on a phone while the desktop is offline. The chart has two accounts' trades, the header shows one balance and Cancel has no usable order list. Establish who runs each service, where it reads and which identity the action carries.

## Ownership

| Request | Follow the decision to its owner |
|---|---|
| Read a channel on this core | MoonProto addresses that core's Telegram reader. After a break the editor needs Ready and a fresh Telegram snapshot. An identical response can still advance its revision. The core's outgoing bot actions have separate request results, like WatchDog actions. A new channel list cannot confirm a different command. The reader editor requires a deliberate proxy choice for this core. Explicitly selecting no proxy clears the setting. Merely receiving its current value does not authorize a write. |
| Send a report in chat | The desktop or station runs MoonTerminal's own bot. `TgHost` dispatch uses that process's sessions, settings, clock, permissions and report replica. Chat works with the Mini App disabled. Closing windows into the [tray](cores.md#installation-local-services-and-keys) can leave a local bot alive. Quitting the client ends its work. A station can keep answering throughout a home network outage. |
| Open an entry on the phone | The bot host serves the page and its answers. After an address change the old menu button can still point at the previous page while a new open command uses the current address. A [Reports-only station](cores.md#what-arrives-on-another-computer) can have history without live orders. An unavailable stream cannot establish that the account has no entries. |
| Ask an agent | [Agent access](#agent-requests) has separate clients, core numbering and grants. Neither Telegram ownership nor moving the bot selects that data source. |

The first paired chat becomes owner. A later viewer starts with no allowed cores. Report scope must preserve **no matches** after intersecting with a group or exchange. Passing an ordinary empty filter down to the database could admit every core. Use the same scope for totals and details. The background chat read checks the original permission again before replying. An owner can see saved history for a removed connection that no longer appears in the live list.

### Moving the bot and bringing it back

1. The desktop saves the pending destination before suspending local delivery. If that save fails, there is no handover. The job compares connections and translates viewer permissions and groups by unambiguous station address. Unmapped IDs are omitted and counted. Missing listing support can prevent a transfer when a translation is required.
2. `transfer_bot` installs the binding, paired chats and bot settings, starts the service and waits for Telegram polling. Local cleanup follows transfer. After interruption, recovery can resume local work on confirmation that both bot and saved token are absent. Silence, a stopped station retaining its token or an unreachable control interface leave open the possibility of a second sender. A separate stage finishes interrupted local cleanup.
3. On return, `station_apply_returned` translates permissions back and accounts for both saved settings and an open draft. A different bot chosen locally in the meantime must keep its binding. A failed local save can leave a returned copy awaiting another attempt. Having that copy and being allowed to poll locally are separate decisions. Check `station_hosts_bot` while the station remains configured.

**Why yesterday's report works but the next card may not arrive.** The transfer plan includes chats, owner, grants, bot configuration, groups and time zone. The separate notification store belongs to the sending installation. Check actual chat rows, saved report views, activation dates, processed trades and outstanding deliveries there. Copying the binding alone transfers none of that history.

* Fresh pairing attempts to create a rule with $100 profit and loss thresholds and a five-minute outage delay. For a transferred chat with no local rule, `settings_row` can show the same defaults at revision zero. Only a stored row can take part in a notification scan. A row storing a report view can itself have revision zero.
* Local core 4 is station core 19. Translating the viewer's grant does not translate a separately saved **only core 4** card rule. Station evaluates that number against its own rows. Apply visibility and the rule to the same [catalog](cores.md#which-server-and-which-listing). Widening an unmapped selection to all cores changes the subscription.
* A stale settings revision gets the current values and a refusal. Preserve fields available only in another editor. Multi-chat saving walks the chats. A refusal on the second can leave the first committed. A reply to the station access edit A → B confirms B. If the trader chose C or even returned to A while waiting, that later choice remains an edit against B.

**One close during transfer.** The old sender may have marked it seen and still have the only queued copy. Stop the sender, check its outbox after receipt replay and carry the authorized chat rows with their views, activation times and processed closes. An unresolved “only these cores” selection can stop the transfer. On return the desktop saves the translated rules before removal on station. For an unmatched local core the old seen history can survive for the same chat and activation time.

**What if the picture is still being drawn?** On the way **to** Station, the desktop checks for pictures waiting or in progress before suspending delivery. On the way **back**, Station is stopped first. The receipt journal and durable queue cannot recover a [picture marked seen but still in memory](#pictures).

An absent chat row offers thresholds with delivery off. Actual pairing still creates initial rules. A read alone does not request a desktop repaint. An accepted edit still can.

## Why a card can be absent

### Same trade, different clocks

A trade opens yesterday at 23:58 and closes today at 00:03. A chat report of closed real trades can assign it to yesterday by entry or today by close. The Mini App summary and close notices use the close. Bot time defines the days. [Core clock offsets](reports.md#time) put each row on that axis. A core ahead of the reader can report a close later than the request's upper bound even within the same calendar day.

**Today** computes the period again. **Next page** on an old message carries its UTC bounds and time basis. Each answer reads rows and totals from one snapshot. A second read of that fixed interval can include a newly arrived row. The view by exchange, core or group is saved per chat. Exchange grouping uses the known venue including market type and DEX. A name alone cannot supply a missing venue.

The Mini App can return cached trades with a read age and refresh in the background. The report cache can hold a response as the phone clock advances. When comparing a trade count with money, check whether funding rows consumed part of the query limit. The Mini App summary reads through the end of the local day and keeps the response time on a cache hit. Its trade list excludes funding **before** limiting rows. The [monetary report](reports.md#money) still includes it.

### Which event starts the clock?

| Expected message | What can include or exclude it |
|---|---|
| A detect or a new position | An ordinary detect needs `ReportToTelegram`. A live opening needs the strategy's `ReportTradesToTelegram` and can be emulated. Capture converts the entry to UTC, accepts a ±120-second window and suppresses a repeated record number. Dispatch starts each new cursor at the end of that core's event queue, then checks age, sequence and chat switches and batches messages. Reconnecting with old open positions should not announce all of them. Reading closed history cannot reconstruct missed detects. Compare [desktop sound](market.md#alerts). |
| A close above a threshold | The replica read skips emulator trades and funding. The owner's current sessions or viewer's allowed cores are narrowed again by the rule. `decide_gate` uses core and record number, starting at the later of activation and 72 hours ago. Adding a core to an enabled rule can admit previously unexamined rows back to the existing boundary. A known miss is marked seen too. Lowering the threshold later need not replay it. |
| A dollar result | A rule for the trade's native currency takes precedence. Otherwise a dollar threshold needs [conversion](reports.md#money), including direct treatment of supported dollar stablecoins. Volume uses the entry alone. One known failure of either threshold is enough to exclude the trade. A known native amount awaiting a rate can wait up to 300 seconds **from the first unknown verdict**. Text can then go out as unchecked, with a later dollar edit if enabled. `decide_charts` drops unchecked outcomes **after marking them seen**. |
| Connection down or back | `DownTracker` times every non-Ready state including initial Connecting and reconnecting, per visible core. Removing it from observation forgets it. Return depends on a previously recorded loss. The announcement flag can survive a restart while the start time cannot. Two ports on one IP can produce different chat notices and one [desktop warning](cores.md#warnings). Disabling the rules clears an old timer. A return after restart can omit an unknown outage duration. |
| Hourly results | The completed hour, a cumulative Today message and a monthly message have separate schedules. Enabling records the current slot. After a pause each schedule takes the latest due slot. Individual hours stay separate. Cumulative messages replace the previous one of their kind. |

**The queue is empty. Why is the card late?** Edit a chat rule while its close scan is reading. The changed revision skips that chat without marking the close seen. A successful pass can still remember the report revision. Editing the rule does not advance it. Two seconds is a minimum interval. In a quiet market with no forced recheck due, the next scan can wait for a report or valuation change, a deadline or a new start. Compare a known threshold miss, already marked seen.

### Decided, queued, received

A background scan must still match the recipient and rule revision on return. For text, the decision and outgoing message can be recorded together. Immediately before delivery `hold` looks up the item again by ID and checks the current grant for its cores. Missing current permissions can mean wait. Unpairing or revocation has a different outcome. A delayed retry in one chat can leave another free to receive. Distinguish a bot-wide Telegram wait from extra per-chat delay. A permanent refusal removes the item. The sender treats an explicit Telegram retry delay as a limit for the bot without doubling the individual chat penalty. A timeout or broken response leaves the initial five-second chat delay without increasing it for a network outage.

Compare two identical snapshots on disk.

* Telegram accepted the message but the network reply was lost. The sender cannot tell whether the message arrived. A retry may duplicate the card.
* The running sender received success but local receipt persistence failed. It retries the receipt. On restart `NotifyStore::open` replays the journal over the snapshot. A durable acknowledgement prevents replay of that delivery. Without it the same message can return. Checkpoint writes the snapshot first and cannot discard newer receipts. Compare the [window-layout journal](workspace.md#restore), which carries a different unit of recovery.

## Pictures

The chart rule has its own switch, thresholds and processed closes. A trader can receive photos with text cards switched off. The chart sender groups chats by trade and works from the earliest decision to queue a picture. Both delays start there, even if the close occurred much earlier.

| Observation | Consequence |
|---|---|
| Settled tape, a printable trade inside the drawing window and an explicit empty line answer | Draw immediately without lines. A trade outside the window is insufficient. Station runs the recorder, while the desktop needs recording enabled. |
| Same tape, known ReportUID but no line result | Allow up to 20 seconds from the decision. Unreadable line history returns a diagnostic result, which ends this wait. No known UID means no such wait. |
| Unsettled tape | Allow up to 90 seconds from that **same decision**. At the deadline a usable print can suffice. Without one skip the picture. Waiting work returns to the queue. |
| Recipient changes choices during rendering | `finish` checks each chat again before queuing the shared photo. Sharing a picture grants no additional access. |

**Restart between two writes.** `save_applies` can persist the seen mark before the drawing enters its in-memory queue. Only after rendering does the photo enter the outbox. A restart in between can leave a seen trade with no queued photo. Restart again after the second write and the delivery ledger matters.

Trace [recording](research.md#coverage) and [order lines](reports.md#picture) independently. A desktop trade window opened later can have more history. The Mini App can read levels without this sender's drawing delay. Even with no printable trades, reading lines can affect [subsequent report writes](reports.md#which-store-failed).

## Control

The control menu binds a confirmation to an action and a deadline. A live owner's **all** choice can be resolved at execution. The Mini App's explicit list is intersected with current visibility and deduplicated. Add C between choosing A+B and confirming. All can acquire C. The explicit list cannot. [Run dispatch](cores.md#what-did-start-start) distinguishes accepted, already running and offline targets. The chat card waits up to five seconds for a matching state or receipt. A later read can show a later change.

Cancel buys requires a connected core and an order-capable host. It counts unfinished `None` and `BuySet` entries. Two BTC entries and one ETH entry give three workers and two market requests. The [feed](exits.md#scope) resolves workers again at send time. The card watches the **current** count for up to ten seconds. A new entry counts too. Disappearance from this set does not distinguish cancellation from a fill.

One cancellation instead checks the core, UID and shown phase. A transition to `SellSet` at the same UID makes the old entry click inapplicable. Single cancellation and market Panic both check readiness before acting. An offline refusal cannot arm Panic locally. A disconnect after admission to the local queue can still prevent feed execution. Neither a local Panic indication nor a sent message tells how much sold.

**Which button text is tested?** Lite controls choose a translation key at runtime. The Mini App dictionary is assembled from `MINI_LABEL_KEYS`. A search for literal translation calls misses both. Core Status supplies the phone with a pretranslated short connection diagnosis.

### One Panic label, three targets

ETH has a real take and an emulated take, both calm. The trader opens the emulated row.

| Confirmation | Which order can change |
|---|---|
| Position card in chat | A single UID. Pages sort by descending number. The question, confirmation and redraw each look up the filled, unfinished row again. Confirmation also checks owner, known core and connection. If a partial fill is still `BuySet` in the SDK, no individual Panic packet is produced and the remainder can still fill. |
| Mini App order row | The core and market. **Both takes can change, including the real one.** The neighbouring Cancel button carries a UID and phase. |
| All positions on the core | A filled real row qualifies ETH. Emulated exits participate once the market is chosen. If the host already sees Panic on the emulated exit, it can count ETH as armed and leave the real take untouched. |

A single-UID lookup can skip sorting. The first matching filled, unfinished row is the one a stable sort would leave first among equal UIDs. That shortcut cannot replace sorting the pages or rechecking the row at confirmation.

**A stop fired during the tap.** A host already showing Panic can answer an `on` request without switching anything. A host seeing calm sends a market switch. If the SDK now sees any exit in Panic it can turn **all** exits there off. For an automatically triggered one it can also request disabling enabled stop-loss, trailing and volume stops. Check the page, the later SDK snapshot and [the core's actual protection](exits.md#stop-ownership).

Strategy selection records the desired check and starting revisions separately from Start checked. The parameter editor uses the strategy kind's schema, a saved value or default, and pending edits while awaiting an answer. Multiple selections expose shared fields. `check_edit` checks each last-edit time, field applicability and input type. One changed strategy can prevent the batch from leaving. Read back saved settings, [running strategies](strategies.md#checked-running-and-allowed-to-trade) and behavior of an already open trade separately.

### Who can reuse an Orders answer?

`mini_orders` captures the visible set and projects orders off the owner's thread. Quantities can stay put while a conversion rate, Panic indication or core name changes. Those are inputs to the answer alongside the order revision. On return a replaced service or revoked access rejects the reply. Changed inputs alone can still allow the captured reply while preventing it from displacing the cached one.

Suppose chat A's answer is current and B's inputs change during calculation. Keeping A's answer lets A hit the cache **even while another calculation is pending**. Overwriting it with B's outdated answer can make that same request return Busy. Validating only on read would prevent reuse of B's old data yet still change what A observes.

A shared order snapshot has a different lifetime from a cached answer. A coin chart can match one row among thousands. While the worker holds the shared rows, the whole old revision can survive an update. When replacing copies with references, check exactly what stays alive across the next database read.

## Phone chart

Preferences include tabs identified by core number and market, the active tab, sizes, take, stop and view choices. Local storage can draw the first screen. Telegram CloudStorage can restore preferences across page address changes. Device-only settings have their own scope. A late read must yield to a newer gesture. Column widths, collapsed folders and editor sections can follow the device across an address change. A delayed DeviceStorage reply must preserve a divider already being dragged. Transferring the bot's chat permissions does **not** renumber saved chart tabs. Check names, market and accessible cores from the current host before trading.

### Who supplies this market?

1. Each coin poll renews interest for 30 seconds. On the desktop that is another chart with book demand. On station the recorder can watch the pair. A ninth simultaneous watch displaces the one expiring soonest. An open trade can keep the displaced tape recording without needing its book.
2. `read_market_span` prefers a live series with a known last tick, otherwise reads recorded tape at the market address and clears sizes when units cannot be established. A newly opened quiet pair can have a price without accumulated tape. Earlier candles use a separate catalog check, local cache and exchange fill. A missing catalog can block that request.
3. Suppose two eligible desktop series cover 10:00–10:09 on A and 10:08–10:10 on B. For the whole request, the live read can pick B by latest trade and a saved trade interval can pick A by duration. Neither selection stitches both together. Last-tick time and reference price can come from A even when B supplied the points. [Freshness](market.md#time-and-units) is a separate question.
4. The book is a separate lookup. On Compact A without levels, `chart_book` can use a recorder source on the same venue, possibly full core B. Orders from the tab still go to A. The scalar `mark_price` can be the latest price, a history print or even an order price. The exchange Mark series travels separately as `mark`.

**Two cursors.** The first poll supplies the window. A visible tick tab on a supporting host can then stream trades and book updates. Orders, totals, Mark and liquidations still arrive by poll. The socket renews access and interest every ten seconds. Loss of the stream returns the tab to faster polling. Without renewal temporary demand expires.

The stream saw 12:00:02 while `pollLast` still says 12:00:00. The next poll must still cover 12:00:01. At the boundary millisecond `Cursor::take` matches repeats one for one. If one old trade is followed by two identical ones, **one is additional**. The expanded boundary carries the old part too. Clipping resets the edge. Switching modes or tabs needs a separate check against late responses, independent of duplicate removal.

### Whose line and whose money?

The coin response can carry orders from authorized cores on the same venue and exact market. Before returning it the host rechecks access to every included core. Closed trades also require matching quote currency, with up to 50 in the window. Highlighting controls the visible lines. Balance and session result in the header stay with the tab.

A earns $10, B loses $4. Both deals can be marked on A's chart while A shows **+$10**. `session_usd` uses valued closes for the selected core and coin from the chosen start, a 10,000-row request bound and a five-second cache keyed by those three inputs. No valued closes and valued closes summing to zero are different answers.

**LONG 2 at 110, +5%.** Buy one coin at 100 and one at 120. At 105 the pair is down 10 before fees. Position sums filled, unfinished rows by side, including eligible emulated rows. The caption takes the first usable non-pending percentage on that core without matching the side. Put the 100 row first and it can show +5%. Reverse the order and it can show −12.5%. Only the percentage changed.

**When the order disappears.** `mini_order_ticks` can hand off to a closed trade using remembered entry data. Without a row key the report lookup uses core, coin and entry fill time within one second and takes the newest qualifying real close. The phone can show Closing until the row is found. Cleanup also checks entry time. A closed row can appear while its market interval still needs catch-up or archive publication. Compare [matching an agent's entry](#which-order-did-it-create).

Detect cards choose the newest detect per market on each visible core **before** display eligibility and lifetime checks, then sort and truncate. A newer ineligible detect can displace a previous phone card while an existing desktop card lives on. Text notifications follow a separate event cursor.

### Dragging and tapping at the same price

On tab A choose B under positions for this coin. The highlighted lines belong to B. The tab still trades on A.

* **Drag B's Take to 102.** `chart_move` uses B and the line UID. Buy and Take require the displayed phase to match. A partially filled entry cannot be dragged as untouched. Moving Take can first turn off Panic on that UID. Moving Stop requires a live row with a stop but does not consume that same phase check.
* **Choose Take and tap 102.** `chart_take` requests the tab's market on A. `first_move_with_orders` chooses one movable group on a later snapshot, ignoring immune orders. Exits have priority. If the exit disappeared and an eligible `BuySet` remains, **the tap can move entries and buy more on A**. It sends one parallel shift. With both sides eligible, follow the earlier side hint from the first matching market row.
* **Hold Cancel or Panic.** The gesture captures the starting tab core and pair. Changing those interrupts it. Changing the highlight alone does not retarget it.
* **Join.** The phone sends the displayed side. `chart_join` requires the same unambiguous side at dispatch. If the short closed during delivery, silently joining the remaining long takes would change a different position’s exits.

### The order was sent and the answer was lost

`chart_order` checks ownership, core readiness, short versus spot, Compact membership, quote, conversion of the requested dollars and known minimum. It starts from that core's working exit settings. A positive stop percentage becomes a negative deviation with panic on price drop enabled. With the phone SL switch off, `stop_pct: null` omits the override. A configured negative stop can still qualify for [AtFill](exits.md#stop-ownership). Take is calculated by direction from the expected entry. Requested price, expected fill and actual fill can differ. The request has no explicit strategy ID and asks for exit synchronization.

1. `sendChartWrite` assigns a fresh intent to a tap. The host checks ownership, looks up chat and intent, and returns a retained answer including a refusal without executing again. Chart Panic instead asks for `on: true` and checks Orders.
2. An unclear reply starts a status check every two seconds for up to two minutes. The page blocks writes by **core and market** but looks up the chart warning by market. While checking B's drag on A's chart, a new entry on A can still be possible.
3. After 15 seconds **from the start of checking**, `absent` can release the lock with “not sent”. The host remembers up to 1,024 results for 600 seconds in memory. Restart or eviction can give the same answer after actual submission. A new tap gets another ID. Two accepted limit orders can double the intended amount. Read orders and fills before deciding whether another entry is needed.
4. A pending stop is registered before placing the order. Immediate queue refusal removes that wait. After acceptance a later pass must bind it to the appearing order. The desktop bot shares the manual desk. Station uses the bot's own desk.

**Change a viewer's rights between placement and fill.** Reconciliation can reconfigure for a newly added chat if old rights stay unchanged. Changing existing access can restart the transport. A transport restart keeps the pending stops. Compare an identical limit entry on each host. Losing the remembered tap neither cancels the first entry nor sends a second. After a fill check the actual stop for that UID. Intent results remain available to the same bot subject to current rights, and clear on a token change or handover. A process restart still loses in-memory work.

Even [sending a new name for a different core](cores.md#can-renaming-a-change-a-pending-stop-on-b) can restart the Station process. A pending pin and an SL already accepted by the trading core are on opposite sides of that boundary.

## Agent requests

Desktop grants allow reads of selected cores while MoonTerminal runs. Station can grant a caller separate strategy, settings and trading rights per core. Editing a strategy and starting trading use different permissions. Switching to this computer requires confirmed disabled station access and an empty grant list. If the reply was lost, the terminal rereads station state. An agent on the station machine has a separate binding. The Windows Classic adapter gives one local bot UID 1 in its own configuration. Another host's 1 may be another account.

### Which state was read?

| Question | Source and limits |
|---|---|
| Where are the trades? | Report tools read the serving host's replica. Synchronization progress observed before SQL can already be older than the rows. No active progress does not guarantee complete history. For recorded market data use venue, native market and interval. For [order lines](reports.md#picture) use core and ReportUID. A missing interval and a recorded interval with no trades differ. |
| Are these fresh market statistics? | The catalog reads retained figures. An explicit refresh correlates the request UID and reports rows applied. Polling its receipt starts no new calculation. A late reply can update the catalog without completing the next request. Chart filter text only matches the market during a wait, so two replies for the same symbol cannot be separated that way. |
| Is the order book live? | A one-off read can return retained levels. A bounded observation has its own cursor. Observers on one pair share subscription demand with each other and charts. Several updates in one pass can produce one retained snapshot. The event and that snapshot need not describe the same update. A disconnect ends observation even while the last book can still be read. |
| Which parameters opened the trade? | Separate [current strategy, schema defaults and runtime](strategies.md), the observer's version archive, the core's own save journal and the worker's fields. The core may cover a station absence. A one-second entry timestamp cannot order a save and a fill within that second. A nearby observation cannot resolve a reused strategy number. |
| How much did I lose? | Aggregates can give a USDT subtotal of valued trades. A native result can establish the sign even when conversion is absent. One unvalued closed trade makes maximum USDT drawdown unknown. The missing loss might have been the largest. |
| What if I left these trades out? | `removal_view` splits before removal. At 30% of ten trades the last three by original close order stay in the holdout even after removing two training trades. Equal close times can straddle the cut. This reuses recorded rows. It cannot recreate later entries under different balances or occupied slots. [Tuner evidence](research.md#sample) also depends on overlapping price intervals. |

**Continuing a read.** Catalog continuation depends on the core, venue, query and ranked rows. A reconnect alone leaves the page usable. Compare a price outside the ranking with one that reorders the results. The event stream is a bounded sequence. Both an old cursor below the retained range and one **above** the new sequence after restart can signal a gap. For a cursor ahead of the stream, resume from the first retained visible event. An empty page alone cannot establish inactivity.

Separate admission, waiting for the owner, waiting for storage and permission to return the result. Report reads can fail busy when both slots are held. The ten-second owner reply timeout does not guarantee that a disk read completed. The two permits also cover backtest preparation and deal lookup. The caller can wait ten seconds for a slot. Cancelling before execution can free a reserved calculator, while a running disk read keeps its slot through completion. An accepted read, log capture or book observation can continue after ordinary renewal while the grant still covers every core. Revocation blocks the result. New calls have their own admission check. Losing permission to see an answer cannot retract a write already dispatched.

### What did approval authorize?

1. `action_preview` holds the action, full expected state, caller, core, incarnation and connection epoch for 120 seconds. A shortened display leaves those retained conditions intact. No command has gone out. The comparison and edit path needs the current strategy snapshot even if an older one remains visible. A fresh copy can overwrite later manual edits. Settle those edits before reconnecting. Station can reinitialize its client. A full strategy send also carries neighbouring folders whose invalid paths can prevent a write.
2. For initial sizing, 100 balance units at 20 give 5 units on a linear market before rounding and limits, without multiplying by leverage. Inverse contracts use amount in coin × price / contract size. A positive `OrderSize` from a selected non-Manual strategy can override the typed amount. A grid can multiply exposure. The preview's amount warning is removed from the comparison at submission. Follow [actual order units](orders.md#price-and-size).
3. `action_apply` rechecks caller identity and permission. A retained submitted operation returns its existing result for that ID. A new submission needs unexpired approval and the same incarnation and epoch. Admission is recorded before entry into the local queue. A lost answer leaves the job capable of continuing. Feed execution rechecks authority and expected state. Move, cancel and Panic also obtain an order guard before SDK dispatch.
4. `preview_matches` compares the facts the action depends on. The same UID can have changed from an entry to its take. A quote change alone need not change a position, while adding one unit to **both** hedge legs preserves the net and increases the amount to close. Check emulation, hedge mode, side and both sizes. Start compares the known checked IDs and running state, falling back to full comparison when membership is unknown. Stop tolerates a change of checks. Cancel and Panic still require the same order lifetime and phase. Closing and reopening the same quantity between observations can still go unnoticed.

**Receipts differ.** Settings need requested fields matching a new full snapshot. Timeout supplies no automatic repeat import. [Strategy writes](strategies.md#writes) can match, be adjusted, be superseded or remain unknown. A rapid intermediate edit may never get its own echo. Confirm every requested attribute. A Start or Stop receipt names the request. Read what actually runs separately. SDK admission of an order is still several steps short of an exchange fill.

### Which order did it create?

The core's order stream does not echo the returned client order ID. Binding compares the baseline with live orders and recent finals by market, side and strategy if specified. One new match with old matches accounted for can bind. Two new matches are ambiguous. Even one is inconclusive if an old order disappeared without a final. The new UID could be its replacement. When locating an order again, creation time and original size when known can help identify a renumbered entry.

After binding, `operation_get` looks for the live order, retained final and report evidence. A closed report with a fill outweighs an earlier inference of cancellation. A cancelled partial fill may leave coins on the account without a separate trade. A just-finished worker can be `pending`. With no order, connection or final, `unknown` says nothing about filled quantity. Station can resume following a saved binding. An old admission receipt alone cannot identify the missing order.

**Two buys fill in the same second.** The trader placed them a minute apart. The phone's fallback can open the latest close matching the fill time. For an already bound operation the agent lookup instead needs a unique row by core, coin, side and **placement time**, adjusted by the measured core clock offset within 2 ms. The same replica can therefore yield the first order for the agent and the second for the phone. Without a usable timestamp, offset or unique match, inferring the first order from the second's result would be unsafe.
