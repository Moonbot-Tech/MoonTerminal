# Which process answered the trader?

[Decision map](../DECISIONS.md) · [Station](cores.md#station) → **Delivery or control** → [Orders](orders.md) · [Report](reports.md) · [Market](market.md)

A trader gets yesterday's report on a phone while the desktop is offline. The chart has two accounts' trades, the header shows just one balance and the Cancel button has no usable order list. Establish who runs each service, where it reads, and which identity the action carries.

## Ownership

The core's own channel reader is separate from the terminal's Telegram bot. Follow [`TgHost` dispatch](../../crates/moon-tg/src/dispatch.rs) to the process serving this chat. On station it uses that installation's sessions, permissions, clock and report replica. Loss of desktop connectivity can coexist with a working bot. A failed bot does not imply that the trading core stopped.

| Check | Why it matters |
|---|---|
| [Station profile](../../crates/moon-station/src/cores.rs) | An installation can have reports without the live orders required for control. An unavailable feed must not be presented as evidence that the account has no entries. |
| [Core translation](cores.md#station) | Local UID 4 can refer to station UID 19. Duplicated addresses or a missing listing can prevent unambiguous translation even if the names match. |
| [Report scope](../../crates/moon-tg/src/report/mod.rs) | A viewer with zero allowed cores must get no records. An empty database filter can mean all cores. Owner history can include removed connections. A notification may narrow this further by rule and by the current host's available cores. |

Moving the bot changes the sender. The [handover](../../crates/moon-ui-gpui/src/backend/station.rs) can persist a pending destination before suspending local delivery. [Recovery](../../crates/moon-ui-gpui/src/backend/station/recovery.rs) distinguishes confirmed absence from a stopped service with saved bot settings. A silent station does not establish that it cannot resume. Check the binding, permitted cores, rules, activation dates, processed trades and outstanding deliveries separately. A successful report command exercises only part of that state.

## Why a card can be absent

* **Open or detect.** [Session event capture](../../crates/moon-core/src/session/lifecycle.rs) and [event dispatch](../../crates/moon-tg/src/notify/events.rs) use cursors. The first observation can establish a baseline. A retained list of old positions on reconnect must not become a burst of new openings. Check the strategy option, event freshness and sequence. Contrast [desktop sound](market.md#alerts).
* **Close.** [`decide_gate`](../../crates/moon-core/src/telegram/notify/trades.rs) considers activation and the last 72 hours. A trade below a monetary threshold differs from one awaiting [conversion](reports.md#money). The latter can wait up to 300 seconds from the first unknown verdict. At that boundary the text path can report an unchecked result. `decide_charts` drops unchecked results **after** marking them seen. A later valuation need not produce a picture. A trade entering at 23:58 and closing at 00:03 can also land on different days in an entry-based report and a close notice.
* **Queued.** [Persistent notifications](../../crates/moon-core/src/telegram/runtime/notify.rs) have their own sequence and [receipts](../../crates/moon-core/src/telegram/notify/receipts.rs). Check that the item still exists, that the recipient can still see the referenced cores and that the sender has current permissions. A delayed retry for one chat need not prevent another chat receiving its message.
* **Accepted remotely.** If the remote service accepted delivery but its response was lost, a retry may duplicate it. If the running sender received success and only local receipt persistence failed, the remaining task is to preserve that receipt. Check the journal plus checkpoint on restart. An empty visible outbox alone cannot distinguish the paths.

## Pictures

[The chart sender](../../crates/moon-tg/src/notify/charts.rs) groups requests for a trade and works from the earliest decision in the group. A report row can beat both market recording and order lines. The intervals below start with [the decision to queue a chart](../../crates/moon-tg/src/notify/tick.rs), even if the actual close happened earlier. They overlap.

There are two durable boundaries. `save_applies` can persist the seen mark before the work to draw the image enters the in-memory chart queue. Only after drawing does `finish` add a photo to the outbox. A restart in between can leave a seen trade with no queued photo. Compare a restart after the photo is already in the outbox.

| Observation | Consequence |
|---|---|
| Settled tape, printable trade inside the requested window, explicit empty line answer | Can draw immediately without lines. A trade somewhere outside the window is insufficient. |
| Same tape, known ReportUID and no line result yet | Allow up to 20 seconds from the decision for lines. An unreadable history returns a result marked unreadable. It does not wait for an absent answer. |
| Unsettled tape | Allow up to 90 seconds from that **same decision**. At the deadline a usable print can suffice. Without one skip the picture. |
| Recipient changes notification choices while the image is rendering | Recheck the individual chat when queuing. Sharing a rendered image does not grant a second recipient access to it. |

Follow [recording and catch-up](research.md#coverage) and [order traces](reports.md#picture) independently. A desktop trade window opened later can have more evidence than the message had at send time.

## Control

The [control menu](../../crates/moon-tg/src/menu/control.rs) associates confirmation with an action and a deadline. A live owner's “all” choice can be resolved at execution. The Mini App's [explicit targets](../../crates/moon-tg/src/mini_app/mod.rs) are intersected with current visibility. Add C between choosing A+B and confirming. A list containing A and B cannot acquire C merely because C is visible now.

[Cancel buys](../../crates/moon-tg/src/control.rs) checks the current session and feed capability. Two pending BTC entries and one ETH entry are three workers but two market requests. The [feed](exits.md#scope) resolves workers again at send time. A count at the start, observed disappearance during the [wait](../../crates/moon-tg/src/menu/control/wait.rs) and the final filled quantity are three pieces of evidence.

### Who can reuse an Orders answer?

[`mini_orders`](../../crates/moon-tg/src/mini_app/reads.rs) captures the visible set and projects orders off the owner's thread. The quantities can stay put while a conversion rate, a Panic indication or the core name changes. Those are [inputs to the answer](../../crates/moon-tg/src/mini_app/cache.rs) alongside the order revision. On return, a replaced service or revoked access rejects the reply. A mere change of inputs can still allow the captured reply but prevent it from displacing the cached one.

Suppose chat A's answer is still current and B's inputs change during calculation. Keeping A's answer lets A hit the cache **even while another calculation is pending**. Overwriting it with B's outdated answer can make that same request return Busy. Validating only on read would prevent reuse of B's old data yet still change what A observes.

[A shared order snapshot](../../crates/moon-tg/src/mini_app/order_capture.rs) has a different lifetime from a cached answer. A [coin chart](../../crates/moon-tg/src/mini_app/charts.rs) can match one row among thousands. While the worker holds the shared rows, the whole old revision can survive an update. When replacing copies with references, check exactly what stays alive across the next database read.

## Phone chart

The [tab](../../crates/moon-core/src/telegram/web/js/tabs/chart/stage.js) owns a market and core. The [chart response](../../crates/moon-tg/src/mini_app/charts.rs) can also include authorised orders on other cores. Changing the highlighted line on B need not change the tab on A.

* **Drag Take.** [`chart_move`](../../crates/moon-tg/src/control.rs) uses the line's core and UID. Buy and Take require the displayed phase to match. A partially filled buy cannot be dragged as an untouched bid. Moving Take can first turn off Panic for that UID. Moving Stop requires a live row with a stop but does not use that same phase match.
* **Tap Take.** [`chart_take`](../../crates/moon-tg/src/control.rs) addresses the tab's market. [`first_move_with_orders`](../../crates/moon-core/src/feed/trade.rs) chooses the first movable group on the later snapshot, ignoring immune orders. Exits have priority. If the exit has already disappeared and an eligible `BuySet` remains, **the same tap can move entries**. It sends one [parallel shift](../../crates/moon-core/src/config/hotkeys/vocab.rs). If both sides qualify, trace the earlier [side hint](../../crates/moon-app/src/manual_trading/panic.rs) from the first matching market row.
* **Place with the SL switch off.** The chart sends `stop_pct: null`. [`compose_order`](../../crates/moon-tg/src/control.rs) starts from the core's group settings. Omitting an override leaves an enabled negative stop eligible for [AtFill](exits.md#stop-ownership). The [desktop bot](../../crates/moon-ui-gpui/src/backend/telegram.rs) shares the manual desk. The [station](../../crates/moon-station/src/tg.rs) has a desk in its own process.
* [Position](../../crates/moon-tg/src/mini_app/trade.rs) can aggregate a side. A percentage taken from one eligible worker need not describe that aggregate. Swap the two contributing rows. The [session amount](../../crates/moon-tg/src/mini_app/charts.rs) is for the selected core, coin and start time, with a five-second cache and a 10,000-row request bound. No valued closes and valued closes summing to zero must stay distinguishable.
* Polling renews market interest for 30 seconds. A [stream](../../crates/moon-core/src/telegram/web/live.rs) can renew separately. The [poll cursor](../../crates/moon-core/src/telegram/web/js/chart/coin-view.js) must still cover the missing middle when the stream has already reached a later print. At the boundary millisecond one old print and two identical incoming ones mean one additional print. A set would lose it. Compare clipping, a stream gap and an old answer after a tab change.
* [`sendChartWrite`](../../crates/moon-core/src/telegram/web/js/trade/order.js) associates a write with one intent. An unclear response can trigger a status poll every two seconds for up to two minutes. After 15 seconds of checking, `absent` can end the check with “not sent”. The [ledger](../../crates/moon-tg/src/mini_app/trade.rs) is in process memory, keyed by chat and intent with a 600-second lifetime and 1,024-entry capacity. After a restart or eviction even an accepted request can be absent. Verify the order state before retrying. Chart Panic takes another route, requesting `on: true` and checking orders.

## Agent requests

[Desktop grants](../../crates/moon-ui-gpui/src/backend/ai_access.rs), [selection of the serving host](../../crates/moon-ui-gpui/src/backend/ai_switch.rs) and Telegram ownership are independent. Check whether a question was answered from a live snapshot, local database or recorded strategy version. A report arriving now can describe a much older state.

For a write-capable host, trace [preview and execution](../../crates/moon-core/src/automation.rs) to the [live check](../../crates/moon-core/src/feed/live/commands/automation.rs). Compare intent, current authority, expiry, process and the object actually affected. The same net position can conceal two larger hedge legs. An unchanged UID can have switched from entry to exit. A request being queued or submitted is different from execution being confirmed. For money, continue to [order units](../../crates/moon-core/src/automation/order_sizing.rs) and the resulting worker.

For a [what-if answer](../../crates/moon-core/src/automation/reports/whatif.rs), the holdout comes from the original ordered sample **before** removal. With ten trades and 30%, the last three remain the comparison set even if two training trades are removed. Check tied close times and [the tuner's sample](research.md#sample) before comparing numbers across tools.
