# Which process answered the trader?

[Decision map](../DECISIONS.md)

The trading core can read Telegram channels itself. MoonTerminal's bot and Mini App use the sessions, clock and [report replica](reports.md) of their host, either the desktop or Station. Moving the bot leaves the AI client's host unchanged. A working report says little about who can cancel a live order.

## Where does a saved tab trade after a move?

The desktop and Station number cores independently. When syncing connections, a unique key can identify a changed endpoint if Station supports address overrides. Translating access through `station_uid_for` requires a unique address on both sides. Even a disabled duplicate can make the match ambiguous.

`UidTranslation` moves viewer grants and the record of closes already handled together. Otherwise one account's trade could suppress another's notice. Missing matches can narrow a grant to zero. Losing a member of an explicit Only rule for trade notices can block the transfer.

**Phone tabs keep their numbers.** A saved BTC tab can reopen on another account after the move. If the new host recognises that number, the market exists and the owner can trade there, Buy goes to that account.

### Who can still send?

A stopped Station with the bot credential can still prevent the desktop from resuming. The handover journal protects against two pollers. Pending messages can block transfer because the old sender owns delivery. Moving the seen marks alone could lose those messages.

A viewer's permitted cores limit totals, pages and details before the read. `NO_MATCH_CORE_UID` keeps an empty intersection from becoming the database's unrestricted query. A later revocation can also block a returning result or a queued message. It cannot recall a submitted order.

## Why did the photo arrive without the text?

A missing desktop card does not settle [detect delivery](market.md#why-sound-without-a-card). Even with Detects off, `tg_detect` can forward an ordinary detect if the strategy snapshot already enables `ReportToTelegram`. An alert firing takes a different path.

Openings come from [live report changes](runtime.md). Close notices scan stored trades. A failed threshold marks a close seen, so lowering the threshold within the same activation skips it. Adding a previously excluded core can expose older unexamined trades still in range.

A chat can restrict text to selected cores. Photos use separate thresholds and seen marks. `decide_charts` considers every visible core. When a required conversion stays unavailable, a text notice can go out marked unchecked and show the dollar amount later. The photo decision discards that result as seen.

The text and its delivery request can reach disk together. Telegram can accept a message and lose the reply, so retry can duplicate it. For a photo, `save_applies` can mark the close seen while the drawing exists only in memory. Restart then loses the picture. Drawing also needs a market trade inside the picture's time range by the deadline. Missing order lines alone can leave a usable picture.

## Which order did the phone touch?

A tab on A can show B's lines and use another core's [order book](market.md). Live prices can stream while orders still wait for a poll. Highlighting B leaves the balance and session result on A. The session starts at device midnight, while Today follows the host's report zone.

Even within A, `paintPosition` puts one worker's first available percentage beside the combined quantity and average entry for a side. It can even take that percentage from the opposite side. A profitable worker can make a losing position look profitable.

### Dragging and tapping at the same price

Dragging B's Take addresses B's worker and checks its phase again. Tapping Take sends A's market. At dispatch `first_move_with_orders` favours movable exits. If none remain, it can move eligible **entries** instead. A tap intended to close can buy more.

Chat Panic on a position targets one worker. Mini App Panic from an order row targets the market, so even an emulated row can affect real exits. When the phone asks for On, `panic_market` checks local state. If automatic Panic starts before the SDK checks again, its market toggle can turn Panic off and [remove automatic stops](exits.md).

### Which stop did the trader choose?

The gesture captures side on touch. `onTradeTap` reads size, take and stop on release. A late cloud restore of untouched presets can change the amount under the trader's finger.

Turning the phone's stop override off leaves `chart_order` using the host's copy of the core's exit settings. Place BTC with a new stop, then ETH without an override. If the host still has the earlier settings when it handles ETH, the second order can write the old stop back.

### The answer was lost

The phone checks the original intent after a lost reply. A remembered success can mean only local queue admission. A [Station restart](cores.md) can erase the result after the bid reached the exchange. The phone can say “not sent” and a new tap can double the entry.

Pinning a stop at the fill needs a separate match. Only submission to the trading client supplies the orders already known at dispatch. The host then needs a new matching line and eventually a filled row. Losing that wait leaves the core managing the entry with whatever protection it has.

### Why did cancelling a bid open another trade's details?

`OrderSnapshot` retains the buy leg's closing time. Even an unfilled Binance Futures cancellation can set it. When the worker disappears, the phone can open the latest real close on that core and coin with a nearby entry time. The lookup omits side and worker identity. Another trade can match, while rounding report dates to seconds can exclude a genuine fast exit.

## What did agent approval authorize?

The desktop offers reads. Station grants actions per core. A preview binds the caller, core and reviewed state. The feed rechecks permission and state at dispatch. `preview_matches` compares both hedge legs for a position close because unchanged net exposure can hide a larger close. Changing checked strategies can invalidate Start while leaving Stop applicable.

### Which order did it create?

The live stream lacks the placement ID. `automation_order_bind` looks for a new worker by market, side and any specified strategy, accounting for older matches and recent finals. Two new candidates together are ambiguous. If only one appears first, **two pending placements can both claim it**. Each searches independently and ignores price. A phone bid waiting for exit settings can appear after a later agent order.

### Why can reopening a backtest show different events?

Station can use another core as calculator while keeping its own recordings. On a cache miss `Run::picture` recalculates the requested tape and variant. [New price history](research.md) can change the events. The warning compares deals, so matching deals can still hide different intermediate events.
