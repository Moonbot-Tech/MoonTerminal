# What a reported trade can tell you

[Decision map](../DECISIONS.md)

## Why can a row disappear while the position stays open?

The core can write an open row when it places the take. Cancelling that exit can remove the row. A replacement may get another record, and a close can update an existing record or create one directly. To learn how much still needs selling, follow the [worker and its exchange orders](exits.md). To recover the result, follow the core's report.

## Why the last record cannot prove recovery

A live close can arrive ahead of missing pages. `startup_start` resumes from a saved checkpoint or, without one, the progress committed with those pages when available. Acknowledging a queued page before it reaches disk could skip it after a restart. Waiting on disk in the feed would delay [live commands](runtime.md). If the shared writer stops taking messages, other cores' reports can stay readable while falling behind.

An older row may have closed offline without changing its number. `OpenRowsWalk` revisits visible open records separately. A visibility check can hide or restore rows within its confirmed range, but cannot supply that close. The new checkpoint commits with visibility. A later live update lacking a deletion flag can reveal a hidden row. A catch-up page omitting the flag leaves it alone.

**The same number can mean a different trade after database replacement.** Hide and restore belong to the core and history epoch in which the records were selected. Retrying old numbers with a fresh epoch could hide unrelated trades. Without the old epoch, a numeric resume can leave stale contents under a reused number. Clearing a connected core’s local replica with reports enabled can start a full download after commit. Those rows can refill the disk.

## Who still counts yesterday's loss?

An overnight loss belongs to today's realised result by close and to yesterday's strategy version by entry. `versions_with_stats` counts hidden rows and uses the stored strategy ID. Hiding a close can remove it from a fresh [tuner sample](research.md) while leaving the older version's profit and the trade's claim on local tape intact. Version totals compare whole seconds. An edit in the entry second can put that trade under a different version from millisecond replay.

**Enabled only** follows the current check mark. A stopped strategy can still qualify. Until the terminal knows any strategy on that core it keeps rows it cannot judge. Once the list arrives, a missing nonzero ID can drop out. Unchecking a strategy can remove its losses from view while [its take still works](strategies.md).

Report and Analytics can attribute a liquidation with no strategy ID by matching a name on the same core. Renaming can break that match. Deleting rows alone targets the confirmed numbers. Deleting the strategy too runs `strategy_purge_rows` again across all dates after removal. A new close can join the deletion while a liquidation identified only by name escapes it.

## What travels from Report to Main?

The click carries the filter that produced the visible row, even during a new query. Main resolves the [market](market.md) and selects closed trades by exact aliases. Opening an open position can therefore give no historical arrow. A Report emulator filter changes which rows compete for space. Hiding simulated arrows after the read cannot bring older real trades into it.

In Auto Overview, all-core history can admit peers in the same venue section beyond the Report selection. `admitted_history_cores` also sets whose session profit can enter the caption, even with arrows hidden or filtered to one strategy. Only matching known account currencies contribute. The [coin menu](workspace.md) separately uses current workspace membership. Narrowing the table to one account can still leave several targets for a ban.

**One trade, two days.** Profit Monitor’s daily totals and the tuner can read historical clock offsets. Desktop Report gets the latest measurement from `report_axis_arc`. With a UTC display, a close stored at 02:20 on a UTC+2 core belongs to 00:20. After a move to UTC+3, Report can place it at 23:20 the previous day.

A click in Report carries its filter into the trade window. In the tuner, `period_history` can instead apply today's offset to a day selected with historical offsets. If both ends then fall outside that day, the tuner has a result but no picture.

## Why can profit change without another fill?

A liquidation can lack its market name. A page outside the visible period can establish COIN-M settlement for the same core and change both the amount and currency of that loss. `coin_m::reexamine_core` matters even when catch-up fills a hole below the existing maximum. Correcting spend and profit together can leave the percentage unchanged.

Analytics also infers whether spend means margin or notional from leveraged closes beyond the period. A rate at trade time starts from the close's UTC minute. At current rates, the same closed trades in different currencies can change their profit ranking without another fill. A sum of percentage returns gives small entries as much weight as large ones and can even reverse the sign of the money result.

Funding can change profit on a day with no trades. The monetary calendar combines matching payments in the same minute that a row sum counts separately. Turnover excludes funding. `traded_volume_sql` uses entry quantity on both legs, so a [joined exit](exits.md) can sell more than the report counts.

## Where did the order stand and what actually filled?

The core and `ReportUID` identify the archived path. A record number usable for local replay cannot request it. A straight line at the report average can conceal every move. Even a recovered line cannot restore missed private fills.

The desktop creates `ExitFillTracker` only with both Orders and Reports enabled. It observes changes in cumulative quantity and proceeds on each exit order. A replacement starts a new sequence. The chart can infer a final piece from the average and remaining quantity. Its price need never have traded as a single fill. Clearing Traces can remove both the archived lines and these observations. Downloading the report again recovers neither sequence by itself.

## How opening one trade can change another replay

If the position lacks ticks, a standalone trade window can ask its own core for the saved chart. That requires a supported non-Compact core and a visible closed row with a surviving file. The tuner's embedded preview skips that request. `file_saved_prints` puts public trades into shared history, so another account on the same venue, DEX and instrument can benefit. Last and Mark can return to the window without restoring the [bid and ask used by a stop](market.md).

A recorded interval can already cover both sides of a late trade. Filling only gaps can then miss that trade even when a fresh chart shows it. The time span alone cannot tell whether the [simulated take](research.md) ever saw the crossing price.
