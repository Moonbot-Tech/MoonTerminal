# Which process answered the trader?

[Decision map](../DECISIONS.md) · [Move the bot](#moving-the-bot-and-bringing-it-back) · [Missing card](#why-a-card-can-be-absent) · [Delivery retries](#decided-queued-received) · [No photo](#pictures) · [Panic](#one-panic-label-three-targets) · [Stale Orders](#who-can-reuse-an-orders-answer) · [Phone chart](#phone-chart) · [Lost reply](#the-order-was-sent-and-the-answer-was-lost) · [Agent](#agent-requests)

Yesterday's report arrives while the home PC is off. The phone shows two cores' trades, one balance and no usable Cancel list. Start with **who answered**, which data that process collected and what the command identifies. A visible page, a chat grant and a live connection to the correct trading core are separate facts.

## Ownership

| Trader's request | What must be running? | Why a neighbouring action can still work |
|---|---|---|
| Read channels on this core | Its Telegram reader over MoonProto. After reconnect the editor needs Ready and a fresh snapshot. | Even an unchanged snapshot advances `telegram_rev`. Outgoing bot and WatchDog actions need their own replies. Proxy selection is per core. Loading a value must not write it back. Selecting none clears it. |
| Send a report in chat | The terminal or Station runs MoonTerminal's bot. `TgHost` uses that process's clock, sessions, permissions and report replica. | Chat works with the Mini App off. Closing to the [tray](cores.md#installation-local-services-and-keys) can keep the desktop bot running. Station can answer during a home network outage. |
| Trade from a phone | The bot host serves the Mini App and needs [live account data](cores.md#what-arrives-on-another-computer). | The native menu can still name an old tunnel until the next poll updates it. A fresh launcher uses the current address. A light Station can have reports and no open-order feed. |
| Ask an AI client | [Agent access](#agent-requests) has its own host, grants, numbering and data stores. | A bot handover does not select the agent's data source. A tool can describe Station while running on the desktop. |

The first paired chat becomes owner. A new viewer starts with no allowed cores. Intersect the viewer's grant with the requested group or exchange **before totals, paging and details**. An ordinary empty database filter can mean all cores. `NO_MATCH_CORE_UID` preserves an empty intersection. The read must still be allowed when its answer returns. The owner can see archived trades after a connection leaves the live list.

### Moving the bot and bringing it back

**Who is allowed to poll?** An unreadable host list or unresolved ownership journal can hold the desktop bot down. Even a known Station with no recent status can keep that hold. A verified unfinished install with no bot token is a distinct case.

1. **Desktop → Station.** At job start recheck saved token, pairings and pending pictures. Journal the destination before suspending delivery. If that fails keep the local sender. Retire the sender off the UI thread, replay receipts and inspect the [outbox](#decided-queued-received).
2. Resolve the destination's actual [core numbers](cores.md#which-server-and-which-listing). `transfer_bot` refuses an existing bot there. It installs the credential, pairing and [chat rows](#which-notices-follow-the-bot), verifies the stopped copy and waits for polling, pairing where needed and notification support. Only then erase the local token and chat bindings from disk and the open draft.
3. **Interrupted transfer.** A stopped service with credentials or a poller of unknown identity can block a second sender. Confirmed absence of both bot and token permits journal cleanup. A pending erase can finish locally. `allows_terminal_bot` still gates polling.
4. **Station → desktop.** Recheck saved settings and the open draft. Stop Station before taking the authoritative pairing and rules. A nonempty outbox can prevent removal and let the old sender resume. Save the translated rules here before removing the bot there. Then `station_apply_returned` can save the local binding.

   A different locally chosen bot must keep its place. A failed final save can leave the only returned binding in memory. On retry an existing Station credential takes precedence over the retained copy.

### Which notices follow the bot?

Local core 4 is Station core 19. Its record 82 was already announced. Station core 4 has a different trade numbered 82. Translating the chat alone could grant the right history while suppressing the wrong close. `UidTranslation::notifications` remaps processed and held closes, pending dollar edits, chart decisions and announced losses. The saved chat row carries the report view and activation times. It does **not** carry an in-memory drawing, the original start of an outage or [phone tabs](#phone-chart).

| Change one fact | Result |
|---|---|
| No unique match for core 4 | Group members and viewer grants can omit unmapped cores. A grant reduced to zero remains empty. A peer without listing support can prevent a required translation. |
| The saved text rule explicitly says “only 4 and 5” | Losing even one member can block the transfer. In the Mini App editor, saving a selection instead keeps the currently visible members and refuses an empty Only. |
| Old local core 5 never moved | On return, `save_returned_rules` can retain its **seen** closes for the same chat and activation time, separately for text and pictures. A later activation has a different history. |
| A message is awaiting delivery | The sender that recorded the decision must finish its own queue. Copying the seen mark and leaving the only message behind would lose the notice. A [picture being drawn](#pictures) is a separate risk on return. |

A new pairing tries to save $100 profit and loss thresholds and a five-minute outage rule. Merely opening Settings for an absent chat row shows suggested values with delivery **off** at revision zero. A stored row containing just a report view can also have revision zero. Pairing leaves existing rows alone. A viewer can therefore read reports without subscribing to notices.

On a stale notification edit the host refuses and returns the new values. A multi-chat save can commit A before B refuses. If the trader changes A → B → C as B is being saved, the returning B becomes the baseline for C. This matters even when C equals A. Preserve fields exposed only in another editor.

## Why a card can be absent

### Same trade, different clocks

Enter at 23:58, close at 00:03. A chat report can count that trade on either day by entry or close. The Mini App summary and close notices use close. [Historical offsets](reports.md#time) and the bot's zone place trades on that axis. Clock skew can push a close past the current read's upper bound.

**Today** recomputes the period. **Next page** retains UTC bounds and time basis. Each read uses one snapshot for rows and totals. A later page can include late arrivals. The chat's grouping also affects scheduled reports. Groups can overlap, so subtotals need not add up. Exchange grouping distinguishes market type and DEX.

**Two midnights on the same phone.** At 00:30 UTC, a 22:30 UTC close from yesterday belongs to today's [chart session](#whose-line-and-whose-money) on a UTC+3 phone. `sessionFromMs` uses device midnight. The Mini App's Today report uses the host's report zone, so a host on UTC still puts that close in yesterday. The summary reads through day end.

The newest-trade list excludes funding before limiting real trades. [Monetary totals](reports.md#money) can include it. Check [cached results](#which-reply-can-arrive-late) too.

### Which event starts the clock?

| Expected message | What starts it and what can suppress it |
|---|---|
| Detect | `tg_detect` can relay an incoming ordinary detect with the strategy's `ReportToTelegram` enabled even with [desktop cards](market.md#one-detect-several-decisions) off. Age starts at arrival. |
| Opening | A [live opening](runtime.md#the-same-fill-arrives-live-and-in-a-page) needs `ReportTradesToTelegram` and can be emulated. Capture converts entry time to UTC, accepts ±120 seconds and suppresses repeated record numbers. |
| Text for a closed trade | The scan skips emulation and funding. Select current sessions for the owner or granted IDs for a viewer, then apply the chat's core rule. `decide_gate` keys by core and record number. The lower time bound is the later of activation and 72 hours ago. A known miss is marked seen. Adding a previously excluded core can admit older unexamined trades within the same activation. Lowering a threshold does not replay a known miss. |
| Photo of that close | An independent activation, thresholds and seen set. `decide_charts` considers **all visible cores**, even with text restricted to one. Text and pictures can be enabled separately. A positive decision still needs [printable tape](#pictures). |
| Connection down or back | `DownTracker` times every non-Ready state per visible session, even initial Connecting. It uses UTC seconds. A recorded loss allows a return notice even if delivery is still pending. Removing the core forgets it without a return. Disabling the rule clears the timer. Restart can keep the announced flag but lose the duration. Two ports can give two notices and one [desktop warning](cores.md#warnings). |
| Scheduled report | Completed hour, cumulative Today and month have independent slots. Enabling records the current slot. After a pause each takes the most recent due slot. Individual hours remain separate. Cumulative messages replace the previous one of that kind. |

**One chat missed the opening, another got it.** Detects and openings share one cursor per core. The first read starts at the end. New chats join the existing cursor. Turning off the last listener clears cursors and unsaved events.

The cursor advances before each chat's batch is saved. Events older than 135 seconds drop out. If a chat has any outbox item older than five minutes, it loses the whole new batch. Clearing the backlog cannot recover it.

**Wait for dollars or skip the trade?** A threshold row for the trade's own currency takes precedence. It uses native profit and entry volume. Otherwise supported dollar stablecoins can count directly, and other amounts may need [conversion](reports.md#money). A missing native amount cannot be repaired by a rate. A known failure on either volume or result settles the decision even when the other is unknown.

Suppose a native profit is known but its dollar value is missing. A qualifying text with no dollar threshold can go out already. With a threshold awaiting that rate, allow 300 seconds **from the first unknown decision**. If still unknown, text can go out marked unchecked. The chart rule needs a value for its caption even without a dollar threshold, unless its native rule supplies one. It discards unchecked outcomes after marking them seen. A later price can edit text without ever starting that picture.

**The outbox is empty. Why is the card late?** A rule edit during a background scan changes its revision. The returning scan skips the changed chat without marking that close seen. The save can retain the report revision. The two-second interval is a minimum. Editing a rule cannot wake the scan by advancing that revision. In a quiet market the next read can wait for a report or valuation change, a forced deadline or a new start.

A held verdict can force a read. A delivered card awaiting dollars can prompt another check after 60 seconds because the valuation might have arrived **before** its Telegram message ID. Waiting cards age out after 24 hours.

### Decided, queued, received

For text the decision and outbox item can be saved together. `hold` looks up the item by ID again before delivery. A missing allow map means wait. A revoked or unpaired chat can lose the item. For a viewer a row disclosing unknown cores differs from a row explicitly disclosing none. Every named core needs permission. A change to one recipient cannot confer access on another.

The sender takes the oldest item for each chat, spacing sends by one second privately and three in a group. One chat's extra delay leaves another eligible. A permanent refusal can remove the item. A Telegram retry deadline can hold the bot without doubling the per-chat penalty. Network or malformed-response failures use the initial five-second chat delay. An item can stay on disk even after delivery.

* Telegram accepted the message and the reply was lost. Retrying may deliver a duplicate.
* The sender saw success but saving the receipt failed. The running sender remembers the success and retries the receipt. `NotifyStore::open` replays durable receipts over the snapshot after restart. Without one, the message can return. A checkpoint has to publish the snapshot before discarding covered receipts. Compare [window recovery](workspace.md#restore).

## Pictures

The sender groups recipients by core and record number. The **earliest** decision in that group starts both drawing waits. A recipient joining a waiting group can therefore get less time. The chart includes one third of the trade's duration before entry, bounded by a ten-second minimum and the configured run-up cap, plus three seconds after close. A print in the archive outside this window cannot make the picture drawable.

| At the next drawing attempt | Result |
|---|---|
| Settled tape with drawable prints and explicit empty line answer | Draw without lines. No ReportUID or an unreadable trace store can also end the line wait. The latter carries a diagnostic. |
| Same tape, known ReportUID, no answer yet | Allow up to 20 seconds from the decision. |
| Unsettled tape or no drawable print | Wait up to 90 seconds from that **same** decision. At the deadline a usable print can suffice even on unsettled tape. Without one skip the picture. Station runs the recorder. Desktop needs recording enabled. |
| Chat switches charts off while drawing | `finish` checks that switch again before adding the shared photo to each outbox. It does not rerun every threshold. Delivery still needs current permission. |

**Restart between two writes.** `save_applies` can persist the seen mark before the in-memory drawing queue receives the job. Only the finished photo reaches the durable outbox. Restart in between can therefore leave a seen close with no photo. The desktop checks for queued or running drawings **before** transferring the bot. On return Station stops first. An empty durable queue after shutdown cannot reconstruct an interrupted drawing.

Trace [recording](research.md#coverage) and [order lines](reports.md#picture) independently. A desktop window opened later can have more data. The Mini App can read levels without this drawing delay. Even with no printable trades, reading lines can affect [subsequent report writes](reports.md#which-store-failed).

## Control

**Add C before confirmation.** A chat question lasts 120 seconds. An attempt consumes it even on mismatch. All resolves the owner's current list at execution and can acquire C. An explicit Mini App list A+B is deduplicated and intersected with current visibility. An already-running core can report success without sending. A batch error cannot recall [Start](cores.md#what-did-start-start) on another member. Chat waits five seconds for matching state or receipt.

**Cancel two BTC entries and one ETH entry.** On an online account core, three unfinished None or BuySet workers yield [two market requests](exits.md#cancel-which-orders). The card follows the current count for ten seconds. A missing bid can have filled. A Reports-only host cannot do this.

A single cancellation checks the displayed UID and phase with `shown_leg`. An entry becoming SellSet at that UID invalidates the click. A partial fill can leave the phase unchanged. Check the [previously bought quantity](exits.md#phase) separately. A disconnect after local admission can still stop [feed execution](runtime.md#feed).

### One Panic label, three targets

ETH has a real take and an emulated take, both calm. The trader opens the emulated row.

| Confirmation | Which order can change? |
|---|---|
| Position card in chat | A single UID. The question, confirmation and redraw each look up the filled, unfinished order again. Confirmation also checks owner, known core and connection. If a partial fill is still BuySet in the SDK, no individual Panic packet is produced. Its remainder can still fill. |
| Mini App order row | The confirmation names all orders for the pair on this core. Both takes can change, including the real one. The neighbouring Cancel button names a UID and phase. |
| All positions on the core | A filled real order qualifies ETH. An emulated exit alone cannot. Once chosen, the market includes emulated exits. If one already shows Panic the host can count ETH as armed and leave the real take untouched. |

**The phone asks for On, the host sends a toggle.** `panic_market` skips the send if the host already sees On. If an automatic stop fires between that check and the SDK's decision, the toggle can instead turn Panic off across the market and request [removal of automatic protection](exits.md#panic).

Chat pages sort by descending UID. Looking up a single filled unfinished row can take its first match without sorting, preserving the order of ties. That shortcut cannot replace the page sort or the later lookup at confirmation.

### Block the next entry or change this strategy?

The open-position card's `order_ban` can send the coin to the core's own list, the owning strategy's `CoinsBlackList` or the **market** to a temporary ban. The first requires the core's list. The second needs a nonzero strategy ID and support for that field. Manual orders may have no such target. The timed ban starts at delivery and uses the [live-action check](runtime.md#feed). None of those choices cancels the entry through the Cancel path.

A check tracks the requested value and starting revisions separately from Start. The phone editor overlays pending edits on saved or default values. For up to 100 strategies on one core it offers shared fields. `check_edit` validates each edit date, field and type. One changed row can stop the batch. A pending value does not establish [what was saved](strategies.md#writes) or [what runs](strategies.md#checked-running-and-allowed-to-trade).

### Which reply can arrive late?

A slow report can finish after the HTTP request timed out. The host can still cache it. The page runs one POST at a time. A chart write can cancel background reads while keeping earlier writes and intent checks. Cancelling the page's wait cannot take back work the host already accepted. A timeframe switch can cancel only chart reads and preserve the same market's metadata.

| Same chat and permission | Within 15 seconds of the read finishing | Later |
|---|---|---|
| Report, same period, zone, deadline and query bounds | Reuse the answer including its original end caption. | Known unchanged inputs allow rebuilding the end caption. A changed report revision, language, names, venue or sort can require a read. With another pending it can return Busy. |
| Trades | Reuse the list with an age counted from **read start**. | For unchanged inputs rebuild current names, exchange and “today” and report zero age. Changed or incomparable inputs can still show older rows with their age while refreshing in the background. |

`reuse` checks the grant before the age shortcut. Changing the viewer's grant excludes the old answer immediately. Changing only a valuation can leave the old total visible inside the reuse interval. A date boundary can change the report request even with no writes. Compare [desktop publication](runtime.md#publication).

### Who can reuse an Orders answer?

`mini_orders` captures visible rows and projects them off the owner thread. Its inputs also include names, conversion rates and Panic indications. On return a replaced service, superseding generation or changed grant rejects the answer. Changed market inputs alone allow the original snapshot to answer the request but prevent caching it as current. A busy market would otherwise keep invalidating every answer before it arrived.

Suppose chat A's cached answer is current and the inputs for B change during calculation. Preserving A's cache lets A hit **even while another calculation is pending**. Overwriting it with B's outdated answer can turn the same request into Busy. Validating only on the next read still changes what A sees.

`OrderCaptures` copies a changed core's table once without traces. Coin charts and Orders can share that revision. A worker reading one market can keep the entire earlier table alive. Removing and restoring a core can repeat its table revision. The store's epoch invalidates those handles. Compare with the [line and table clocks](runtime.md#rows) before changing how often a copy is made.

## Phone chart

The phone can open from local storage before Telegram CloudStorage replies. A local edit protects a preset list and its selection together. A [tap in progress](#which-price-and-which-stop-leave-the-phone) need not count as an edit.

**Move the bot, reopen a saved tab.** [Local core 4 became Station 19](#which-notices-follow-the-bot), but the phone saved `4|BTCUSDT`. On Station that number can identify another account. The name and balance now describe Station 4. If the owner can trade there and the market exists, Buy targets it too. Migration translates chat permissions and notifications but keeps the tab’s numeric target.

### Who supplies this market?

1. Each coin poll renews interest for 30 seconds. On the desktop that is another chart with book demand. On Station the recorder can watch the pair. A ninth simultaneous watch displaces the one expiring soonest. An open trade can keep the displaced tape recording without needing its book.
2. `read_market_span` prefers a live series with a known last tick, otherwise reads recorded tape at the market address and clears sizes when units cannot be established. A newly opened quiet pair can have a price without accumulated tape. Earlier candles use a separate catalog check, local cache and exchange fill. A missing catalog can block that request.
3. Suppose two eligible desktop series cover 10:00–10:09 on A and 10:08–10:10 on B. For the whole request, the live read can pick B by latest trade and a saved trade interval can pick A by duration. Neither selection stitches both together. Last-tick time and reference price can come from A even when B supplied the points. [Freshness](market.md#time-and-units) is a separate question.
4. The book is a separate lookup. On Compact A without levels, `chart_book` can use a recorder source on the same venue, possibly full core B. Orders from the tab still go to A. The scalar `mark_price` can be the latest price, a history print or even an order price. The exchange Mark series travels separately as `mark`.

**Live tape, slow orders.** First seed a visible tick tab by poll. Only then can a supporting host stream trades and book changes. While connected, the page can slow polling to two seconds for orders, positions, deals, Mark, liquidations and session result. The socket renews access and market interest every ten seconds. Of four admitted sockets, viewers together can occupy three. A busy or lost stream can leave the tab on faster polling. A moving last price cannot certify that the latest [order phase](exits.md#phase) reached the phone.

**Two cursors.** The stream saw 12:00:02 while `pollLast` still says 12:00:00. Polling from the stream time could lose a liquidation at 12:00:01. At the boundary millisecond `Cursor::take` matches repeats one for one. One old trade followed by two identical ones gives **one additional trade**. The expanded boundary carries the old part too. Clipping resets the edge. A change of tab or mode needs a separate generation check to reject replies from the previous view.

**An empty start to the chart.** The tick tab can extend left with one-minute candles clipped at the earliest held print. A missing catalog can block this route while the existing tape remains readable. A pending candle request invites another check in three seconds. A failed history request, even a 404, backs off for 30 seconds. The normal refresh is a minute. Station lends this route the [agent candle cache](#which-state-was-read). Its own one-minute tab and a [core request for candles](market.md#when-a-candle-request-changes-cancel-all) need separate tracing.

### Whose line and whose money?

The coin response admits visible cores on the tab's venue and projects the exact market's orders. A viewer receives no movable UID. On completion the host rechecks permission for **every included core**. Closed deals also require a matching configured quote before the limit of 50. Highlighting can change the lines without changing the tab's balance, session result or trade target.

A earns $10 and B loses $4. With matching quotes both deals can be marked on A's chart while A shows **+$10**. `session_usd` sums valued closes for the selected core and coin since the [device's chosen start](#same-trade-different-clocks). Its request is bounded at 10,000 rows. The five-second cache keyed by those three inputs can also hold no value. An empty value can mean no valued closes. A sum of zero requires at least one. The page starts asking for this field only after the host has returned a book key.

**LONG 2 at 110, +5%.** Buy one coin at 100 and one at 120. At 105 the pair is down 10 before fees. The caption combines [quantities](exits.md#phase) by side, including eligible emulated rows, but `paintPosition` takes the first usable non-pending percentage on that core, even from the opposite side. Reverse the two rows and +5% becomes −12.5%. The percentage describes one worker beside a position total.

An ineligible event can displace the previous detect on the phone while the [desktop card](market.md#one-signal-on-the-desktop-and-phone) lives on. Chat alerts follow the [event cursor](#which-event-starts-the-clock).

### When the order disappears

When a worker finishes or disappears, `mini_order_ticks` can use the last Orders snapshot. A viewed chart keeps its own copy for up to a minute from the last view, ahead of a late list reply. Completion checks the stored time before releasing that copy because a new execution may reuse the UID.

A saved report key identifies a row directly. For the handoff from a live order, `OrderSnapshot` retains **the buy leg's close time** as `entry_fill_time_ms`. On Binance Futures even an unfilled cancellation can set it. The [desktop line](exits.md#when-a-line-outlives-a-row) checks for execution before marking a fill. The phone can search on a positive timestamp alone.

The lookup takes the newest real close for this core and coin with BuyDate within one second of the stored time and CloseDate no earlier than the stored time. Both report dates here have whole-second precision. Neither side nor worker UID distinguishes the candidates.

* If the phone captured a cancellation at 12:00:00.200, another trade entered at 12:00:00 and closed at 12:00:02 can match. Seeing its chart cannot prove the cancelled bid filled.
* For a genuine fill at .200, a report with CloseDate 12:00:00 fails the second check even if the exit was at .800. The chart can stay in Closing. Compare [the agent's placement-time match](#which-order-did-it-create).

**The trade appears, its chart fails.** The owner’s Trades list can read a disabled core's closed trade from the replica. `mini_trade_ticks` checks for a currently visible session both before the read and before answering. A disconnected session can still exist. A disabled one disappears. Complete tape cannot grant access to its chart.

**The sheet opened before the photo.** For a positive holding interval `read_trade` can use recorded prints covering the trade before the requested five-minute margins have settled. Otherwise it can resolve the replay address, try market tape and held terminal coverage and start a replay request. A missing catalog or a long-running job can mean catching up. A daily archive not yet published can mean waiting for publication. Compare [photo eligibility](#pictures), [source coverage](research.md#coverage) and [shared download limits](runtime.md#when-a-deal-window-competes-with-a-download).

### Dragging and tapping at the same price

On tab A highlight B. B owns the visible lines. The tab still trades on A.

**When does a long press pick the order?** Start with no orders on A. The first poll showing one switches the highlight to A. If this happens before the hold timer fires, `lineNear` can pick A's line under the finger. If the timer already captured B and B's line stays hidden, releasing sends nothing.

* **Drag B's Take to 102.** `currentLine` matches core, UID, kind and movement permission on release. Buy and Take must still be in the displayed phase. `chart_move` rechecks the live row on B. The market string keys the page's lock and is omitted from this move on the wire. A partly filled entry cannot be moved as untouched. Moving Take can first turn Panic off on that UID. Moving Stop requires a live row with a stop but can outlive a phase change.
* **Choose Take and tap 102.** `chart_take` sends A's market. `first_move_with_orders` chooses one eligible group on a later snapshot, skipping immune orders. Exits have priority. If the exit disappeared and an eligible BuySet remains, **the tap can move entries and buy more on A**. It sends a parallel shift. When both sides qualify, the [side hint](exits.md#moving-a-price-or-a-group) comes from the first order on that market.
* **SHORT in the caption, Take moves LONG.** Put an unfilled short entry first, then a movable long take and a short take. Remove just the entry on the PC. The phone's `followPosition` sees the same filled positions. Its caption can keep SHORT while the next tap takes the new first row's side, LONG.
* **Hold Cancel or Panic.** The gesture captures the starting tab and pair. A changed tab, hidden button or lost capture can interrupt it. A highlight change alone cannot retarget it. Cancel targets that market's buys. Panic requests `on: true` and follows [market state](#one-panic-label-three-targets).
* **Join vs Split.** Join sends the displayed side. `chart_join` needs at least two active real SellSet rows without click immunity on the displayed side, and fewer than two on the other side. If a short closed in between, silently joining long takes would change another position. Split instead asks for the market's single sell in fixed parts.

### Which price and which stop leave the phone?

A fresh book can supply the exact decimal of the closest level. At ten seconds without an observed book change it dims and `orderPrice` can fall back to the price under the finger. A new book can move the valid hit area even while the finger stands still. On release the current area and the **painted** price tag matter. A cancelled pointer, stale tag or changed side can prevent a send.

**Which size did the trader choose?** Start a one-tap spot buy with 50 USD selected. During the gesture the cloud restores 500 USD on the same tab. If the size was untouched this session and the price and side still pass, `onTradeTap` sends 500 USD. The gesture captures the side but reads size, take and stop on release.

An entry needs a selected size. Take can move an existing group without one. Choosing a take preset disables fine take. Clearing it leaves no requested take. `chart_order` checks ownership, readiness, short versus spot, Compact membership, quote, conversion from dollars and the known minimum. Below minimum is refused. A leverage change is a separate action using a known futures maximum. The core puts the price on the exchange grid.

**SL off on the phone can write an old stop back.** Start at −3%. Request −2% on BTC, then turn off the phone override for ETH. With `stop_pct: null` the host queues its last snapshot of the exit settings. If the BTC echo arrived before the host handled ETH, that snapshot says −2%. Otherwise ETH can put −3% back on the core. Both entries can need their own [pin at fill](exits.md#matching-a-later-stop-to-one-order).

A selected take is calculated by direction from the expected entry. Submitted price, expected fill and actual fill can differ. There is no explicit strategy ID. The order requests [exit synchronization](orders.md#dispatch) without committing the phone presets as a desktop group.

### The order was sent and the answer was lost

There are **three separate answers** for the same tap.

1. **Did the host run it?** `sendChartWrite` issues one fresh intent. The host first checks the owner and then looks up chat and intent. A retained result, even a refusal, is returned without another submission. An unclear answer starts an intent check every two seconds for up to two minutes. The check uses the owner's queue behind earlier writes. Chart Panic instead uses Orders.
2. **Did the trading client take it?** A successful host response can mean local queue admission. For a qualifying stop the desk registered a wait before queuing. Only successful submission to the trading client signals `StopArm` with a timestamp and the orders known **at dispatch**. A refused or stale command loses its own sender. A different order appearing while this click was waiting for settings must not acquire its pin.
3. **Which worker received protection?** Match the submission to a new eligible line within 60 seconds of dispatch. Different stop instructions competing for the same candidate can leave the market needing a check. Once bound, AtFill can wait hours for a resting bid. A line can precede the filled table row. The later price write has its own result. Check [what the core actually armed](exits.md#matching-a-later-stop-to-one-order).

**Which market is locked?** `writeLocked` checks both the shown tab and the requested target. While checking B's drag on A's chart, another order on A can still be possible. While checking A itself, a drag targeting B from A can also be blocked. The inline warning matches market alone. A fresh Orders read can retire feedback without resolving the intent.

**“Not sent” can describe a lost record.** The host remembers up to 1,024 results for ten minutes in memory. After 15 seconds of checking, the phone can treat an absent record as permission to retry. A host restart can erase that record after submission while the bid still works. A new tap gets a new ID and can double the entry. The lookup establishes only what the host remembers.

**Change a viewer's rights between placement and fill.** Adding a chat without altering existing rights can reconfigure the service in place. Changing a grant can replace the transport and discard stale read caches. The stop desk survives. The same bot can retain intent results subject to current rights.

A token change or suspension for handover clears them. Desktop shares the chart's manual desk. Station keeps the bot's desk in memory. [Restarting all of Station](cores.md#can-renaming-a-change-a-pending-stop-on-b) loses the outstanding pin as well as the tap result. It does not cancel the exchange bid.

## Agent requests

**Which installation did the client open?** Desktop read grants apply while MoonTerminal runs, in that data folder. A configured application or an answering stdio bridge can outlive the host. A successful tool call is stronger evidence. Station can separately grant reading, strategy changes, settings and trading **per core**. Editing a strategy and starting trading use different permissions. A local agent on the VPS has its own binding. A Windows Classic adapter can expose a single bot numbered 1. Another host's 1 can be another account.

**Reconnect or replace a row?** With desktop AI access enabled, `Grant::follow` reads configured core IDs, including rows without a live session. A saved denial belongs to the UID. An address edit preserves it. A new UID defaults to read access, even for the same named core. A display filter cannot define this permission.

Changing AI access can take effect immediately, outside the Settings draft. Choosing this PC asks Station to disable access and revoke clients first. A lost reply calls for a fresh observation of disabled access and empty grants. Closing Settings cannot stop a backend switch already under way. This protects against trading a number from the wrong [core list](cores.md#which-server-and-which-listing). Moving Telegram does not do this translation for an AI client.

### Which state was read?

| Question | Source and limits |
|---|---|
| Where are the trades? | The serving host's replica. Progress observed before SQL can lag the rows. An idle sync can still have gaps. Look up market history by venue, raw market and interval, [order lines](reports.md#picture) by core and ReportUID. A recorded quiet interval differs from a gap. |
| Are these fresh market statistics? | The catalog reads retained figures. An explicit refresh correlates the request UID and reports rows applied. Polling its receipt starts no new calculation. A late reply can update the catalog without completing the next request. [Chart filter text](market.md#who-still-wants-the-market) uses a shared slot. During a wait it matches only the market, so two replies for the same symbol cannot be separated that way. |
| Is the order book live? | A one-off read can return retained levels. A bounded observation has its own cursor. Observers on one pair share subscription demand with each other and charts. Several updates in one pass can produce one retained snapshot. The event and that snapshot need not describe the same update. A disconnect ends observation even while the last book can still be read. |
| Which parameters opened the trade? | Separate [current strategy, schema defaults and runtime](strategies.md), the observer's version archive, the core's own save journal and the worker's fields. The core may cover a station absence. A one-second entry timestamp cannot order a save and a fill within that second. A nearby observation cannot resolve a reused strategy number. |
| How much did I lose? | Aggregates can give a USDT subtotal of valued trades. A native result can establish the sign even when conversion is absent. One unvalued closed trade makes maximum USDT drawdown unknown. The missing loss might have been the largest. |
| What if I left these trades out? | `removal_view` splits before removal. At 30% of ten trades the last three by original close order stay in the holdout even after removing two training trades. Equal close times can straddle the cut. This reuses recorded rows. It cannot recreate later entries under different balances or occupied slots. [Tuner evidence](research.md#sample) also depends on overlapping price intervals. |

**Which reader is busy?** An owner call can expire after eight seconds in the queue. The caller's ten-second wait for the owner does not bound the subsequent disk read. Two report permits cover local report queries, deal lookups and backtest preparation. A caller can wait ten seconds for one. Cancellation while waiting can release reserved work. Once running, a blocking reader holds its permit through completion.

A normal token renewal can leave a read, capture or observation alive while the grant still covers every core. Revocation can block the answer but cannot recall a write already dispatched.

`report_chart` and `strategy_edit_history` instead compete for two separate core-request slots. A Compact core cannot supply the stored chart, and the build has to be known and capable before it is even asked. A build unknown during [restart](cores.md#what-came-back) and a valid empty history mean different things. Saved chart data needs 7.73 N12, the edit journal N11. A history request can span several pages under one slot.

**Continue without skipping data.** `recorded_archive` rereads each page. Keep venue and raw market fixed. Finish row continuation before the next inclusive time page (up to 15 minutes). The leftmost price can be inherited inside a recorded span, never across a gap. Check [coin vs contract units](research.md#what-the-library-receives) per row.

A catalog continuation depends on venue, core, query and the ranked rows. A reconnect alone can leave it usable. Compare a price outside the ranking with a change that reorders the results.

The event stream retains 512 events and returns up to 100 visible entries. A nonzero cursor behind retention or **ahead** of a restarted stream can signal a gap. Ahead resumes at the first retained visible event. A client must poll. An empty page cannot establish inactivity. Log captures share delivery with other readers and cannot enable a desktop log disabled in Connections.

**The next read finds more bars.** `market_candles` can return what the host has after waiting up to 20 seconds while the public exchange fetch continues. The [phone's history](#who-supplies-this-market) can share that cache. Its recent window asks for the missing beginning. An older closed page can ask for the span of internal holes as well. Neither that Mini App history fill nor the agent's public fetch chooses a market on the trading core through the [CoinCard path](market.md#when-a-candle-request-changes-cancel-all).

### Why can a backtest read need the calculator?

`backtest_run` needs read permission. It returns a handle. The desktop uses its library. Station sends the computation to the strategy core or an explicitly selected calculator with its own permission check. Switching the calculator does not move the source of recordings. Each host reads its own tape file. Compare venue, settlement currency and [actual coverage](research.md#coverage).

* One host can calculate one job at a time. The latest four runs are held in memory and looked up by caller and handle. Access is checked again as the run advances. Reading progress or stopping an existing run needs no database reader. Asking for events can.
* Strategies named together share an account and trigger keys within a tape. Each tape starts a new account. This differs from [the desktop tuner's separate jobs](research.md#why-adding-a-strategy-can-remove-a-run). `same_tapes_as` reuses selected pieces after checking venue and currency. The new run can still use changed saved strategies or newly available prices.
* Event detail can reuse the last calculated tape and variant. Otherwise `Run::picture` prepares that pair again and needs the calculator. New candles or prints can change the answer. `differs_from_run` compares the entry time, entry price and exit of each deal in order. An unchanged count can still yield a warning. Matching deals alone cannot establish that every intermediate event was identical.

### What did approval authorize?

1. `action_preview` retains a single core, caller, action, expected state, connection epoch and operation incarnation for 120 seconds. A shortened display leaves the retained checks intact. Nothing has been submitted. A strategy edit can list up to 500 strategies of one core. An invalid field, a missing strategy or an outstanding edit on a target can prevent the entire request.
2. `action_apply` rechecks identity and permission. A retained submitted ID returns its existing receipt. A fresh submission still needs unexpired approval and the same epoch and incarnation. The journal records admission **before** the local queue. Queue failure can therefore follow an admission record. A lost reply can leave work running. The owner can retain submitted operations in memory for 24 hours, subject to earlier eviction under pressure.
3. The [feed](runtime.md#feed) rechecks authorization, expiry, any bound connection proof and expected state. Orders, positions, Panic, leverage and hedge mode require the venue proof. Engine and settings changes can have a preview without one. A proof pins the client, transport generation, identity, market and account. Even an identity refresh reporting equal values can invalidate the old proof. Move, Cancel and Panic also take the current order guard for SDK dispatch.

**Ready without a writable strategy list.** Station can replace the SDK client after a lost link or interrupted initialisation. It can ask a capable core once for a missing snapshot but defers while an edit is open, since a full replacement could lose it. Desktop retains the client for charts and orders. [Retained data](cores.md#what-came-back) can arrive before fresh list, schema and runtime evidence.

| What changed after review? | What `preview_matches` and the action-specific checks protect |
|---|---|
| Order price changed at the same UID | Move compares the complete reviewed order. Cancel and Panic require the same local lifetime and phase. A transition from entry to take invalidates the old request even if the number survives. |
| One unit was added to **both** hedge legs | The net is unchanged, the amount to close is larger. Position Close compares both sizes, direction, overall size, emulation and hedge mode. A price change alone need not interfere. Reopening the same quantity can go unseen. Check [who carries the stop](exits.md#two-sides-of-one-close) on a limit close. |
| A different strategy was checked | Start compares known checked IDs and running state, falling back to the full comparison when checked membership is unknown. Stop tolerates a change of checks. |
| A listed strategy already had the requested value | Its full before and after still participate in validation. It can block the batch if changed after preview. Only changed IDs are sent as edits in the [strategy write](strategies.md#why-editing-sl-can-put-an-old-tp-back). A neighbouring invalid folder can still obstruct submission. Individual results can differ. [Refresh working buys](strategies.md#the-order-already-on-the-book) can reach entries the desktop editor would leave alone. |

**How much can this place?** On a linear market 100 balance units at 20 initially estimate five base units without multiplying by leverage. Inverse contracts use coin amount × price / contract size. A selected non-Manual strategy's positive `OrderSize` can replace the typed amount. Grid orders can multiply exposure. The emulator's `amount_warning` can depend on current market and buying power. It is removed from the submission comparison. Recheck [actual order units](orders.md#price-and-size) and remaining quantity.

**A receipt can outlive the state it describes.** Working settings need matching requested fields in a new full snapshot. Silence does not trigger another automatic import. A saved strategy can now match a superseded revision without establishing that the earlier submission was confirmed. Compare requested fields, the actual echo and the present observation separately.

From 7.74 F6 a matching Start or Stop receipt can confirm processing. A newer automation switch replaces the earlier wait. Losing the connection ends the wait unknown. Neither the receipt nor a timeout describes [which strategies run](strategies.md#checked-running-and-allowed-to-trade).

### Which order did it create?

The core's live stream does not echo the client order ID returned at placement. `automation_order_bind` compares the pre-dispatch list with current orders and [recent finals](runtime.md#which-orders-survive-a-stall). Match market, side and strategy if explicitly supplied. Without a specified strategy, attaching Manual must not rule out the correct order.

| After dispatch | What can be identified? |
|---|---|
| One new match, every old matching order accounted for | The new worker can bind, even if already removed with a final state. A renumbered old entry can be recognized by creation time and original quantity when known. |
| Two new matches | Ambiguous. The request ID alone cannot pick one. |
| One new match and one old order gone without a final | Still inconclusive. The new UID could represent the repriced or recreated old entry. |

**Two requests, one UID.** Submit two longs at different limits on the same core and market, with no strategy, before either worker appears. If both appear together the result is ambiguous. If one appears first, `tick_traces` can bind **both requests to it**. Each search runs independently, ignores price and stops at its first unique match.

On Station even a phone bid queued first can appear second. The phone waits for [exit settings](orders.md#why-a-later-cancel-can-run-first). An approved agent placement goes straight from the feed to the SDK after its own checks. The [stop desk](exits.md#when-one-click-produces-two-candidates) has a different baseline and checks price.

After binding, `operation_get` can return a live worker immediately or wait for a final. A report confirming a fill outranks inferred cancellation. Even confirmed cancellation after a partial fill can leave coins without a separate report. Unknown quantity cannot establish zero. A disconnected core can still have a report. An unknown outcome cannot justify another entry.

Station can resume following a saved binding from its journal after restart. An old admission record alone cannot identify an order. Even for a known order distinguish the latest observed quantities from the confirmed final state and from the exchange's own record.

**Two buys fill in the same second.** They were placed a minute apart. The [phone fallback](#when-the-order-disappears) can open the newest close near the buy leg's end. An already bound agent operation instead needs a unique report row by core, coin, side and **placement time** adjusted by the measured core offset within 2 ms. The same replica can return the first order to the agent and the second to the phone. Missing offset, creation time or uniqueness prevents that attribution.
