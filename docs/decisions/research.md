# Would a wider stop have kept the trade alive?

[Decision map](../DECISIONS.md) · [Recorded evidence](reports.md#picture) → **Reconstruction and search** → [Save](#apply) → [Next live order](strategies.md#apply)

The price recovered after an actual stop. A wider stop might have let the trade recover. It might also have kept capital tied up when the next signal arrived. Which question can the selected calculation answer?

| Calculation | What is held fixed | What can change |
|---|---|---|
| [Filter an observed sample](../../crates/moon-core/src/db/tuner/mod.rs) | The trades that actually entered, their recorded features and outcomes | Which observations survive. No new entry can appear from filtering. |
| [Replay a deal](../../crates/moon-ui-gpui/src/analytics/tuner/ticks/load.rs) | One reported trade and its surrounding evidence | An exit, and for supported entry models the entry itself. Independent deal rows do not make one continuous account simulation. |
| [Run a strategy on tapes](../../crates/moon-backtest/src/tuner/tapes.rs) | The chosen stretches, supplied fields and the model's inputs | There can be entirely different entries or none at all. Check which state is shared between runs before drawing conclusions about simultaneous positions. |

## Evidence

A bid was placed under version A, version B was recorded before it filled, the stop was moved by hand and the editor now shows C. [Deal selection](../../crates/moon-core/src/db/tuner/ticks/deals.rs), [field lookup](../../crates/moon-core/src/db/tuner/strategy_read.rs) and the fields supplied to a new run have different dates. Recognising the strategy kind and knowing the settings at order creation are separate problems.

For the replay, check the core, strategy ID and time passed to `values_at`. `load_raw_json_at` looks for a covering version and can fall back to the earliest available record. Even a successful lookup of B at entry cannot recover a later per-order edit. Compare the [reported facts](reports.md#identity), [version boundaries](strategies.md#history) and [line verification](../../crates/moon-tape-model/src/ticks/verify.rs). A plausible matching exit price alone cannot prove the trigger, path or who initiated the sale.

## Coverage

A missing market address, a market with no retained prints, a hole during the position and too little history **after** the exit have different remedies. Follow [row admission](../../crates/moon-ui-gpui/src/analytics/tuner/ticks/tail.rs) and [readiness](../../crates/moon-ui-gpui/src/analytics/tuner/ticks/readiness.rs) separately. A recorded tape, an admissible comparison and an actually replayable row need different evidence. A short tail may still be extendable. Refusals, time and [expiry boundaries](../../crates/moon-ui-gpui/src/analytics/tuner/ticks/rows.rs) can change the answer without a new report row.

The [recorder](../../crates/moon-core/src/market/tape_recorder/mod.rs) lets activity run ahead of the normal filing frontier by ten seconds. In the [tape planner](../../crates/moon-market-record/src/tape/plan.rs), a print for 12:00:05 arriving at 12:00:12 can still be filed if the committed frontier is :02. At a frontier of :05 it is already late. [Adding coverage](../../crates/moon-market-record/src/store/trade/add.rs) can also exclude already recorded spans. Two tapes with identical endpoints may differ at the only print that crossed the stop.

A [trade window](reports.md#picture), [automatic deal recovery](../../crates/moon-ui-gpui/src/analytics/tuner/ticks/fetch/autoload.rs) and [collection download](../../crates/moon-ui-gpui/src/backend/tape_download.rs) have separate work and completion states. One may help the others by filling a shared store. Progress on a collection is weak evidence for one specific deal. Local and station recorders need not have filed the same interval yet. Separate a pending coverage query from an answer with no data. For remote reads compare [the shared fetch gate](../../crates/moon-market-record/src/fetch/gate.rs) as well as the queue. A success on an earlier request cannot cancel a later refusal for other consumers.

**One millisecond can contain several prints.** The [station](../../crates/moon-station/src/pull.rs) pages a tape by time. The [reader](../../crates/moon-remote/src/station/pull.rs) can resume at the next millisecond but cannot request the third print within the previous one. All prints at the cut must travel together, even if that first group exceeds the normal page budget. If a new piece cannot start on a partly filled page, resume at its start. [Filing earlier pieces](../../crates/moon-ui-gpui/src/analytics/tuner/ticks/fetch/station.rs) can succeed before a later request fails. That failure says nothing about whether the missing stretch had trades.

### What the exit needs from before the fill

A long has a fixed take at 101. The first print after the order reaches the book is 102. What was the last price when it arrived? At 100.20 the model treats the take as resting and fills at 101. At 102 it treats the same take as immediately marketable and uses the first print at 102. These are [replay decisions](../../crates/moon-tape-model/src/ticks/exit/line.rs). An actual fill requires [execution evidence](reports.md#picture).

Before the entry fills, a valid print replaces the previous price for the line. Keep the last such print, including ties at the fill, then process the interval while the take is travelling. A [stop based on an average](../../crates/moon-tape-model/src/ticks/exit/stops.rs) can depend on **every earlier print**. Discarding all earlier prints can therefore change both results.

## Where a gap matters

The original position was open from second 20 through second 30. Those ticks are missing. A stop that first becomes eligible at second 36 cannot trigger in the gap. A variant enabling it at second 16 might. Keep other moving exits out of this comparison, then add one back.

[`cross_hole`](../../crates/moon-tape-model/src/ticks/exit/line.rs) checks what could have acted. A rule following price, a pending SellLevel move or a deferred adjustment can invalidate the argument. For an active stop compare both distance and trigger speed against the [known evidence](../../crates/moon-tape-model/src/ticks/gap.rs). A farther but faster stop may still fire first. [`TapeGap::of`](../../crates/moon-tape-model/src/ticks/gap.rs) can represent several holes inside the trade as one uncertain interval, from the end of the first covered span to the start of the last. Two candles with the same high and low also allow opposite orders of first contact.

* A positive move count alone cannot enable [SellLevel](../../crates/moon-tape-model/src/ticks/exit.rs). The delay must be nonzero and the lookback positive. A long needs the high over that lookback. Suppose it is 120 on the covered part of an hour. One bar completing coverage straddles the hour's start. If its high was 110 the answer is still 120. At 130 we cannot tell which side of the boundary set the high. [Verification](../../crates/moon-tape-model/src/ticks/verify.rs) judges a shortfall only through the earlier of the archived fill and reported close, or the close if no fill was recorded. A variant still open at a later adjustment can be unjudged even when the original exit is verifiable.
* [SellLevel](../../crates/moon-tape-model/src/ticks/exit/sell_order.rs) and [PumpMove](../../crates/moon-tape-model/src/ticks/exit/pump_move.rs) ask for extremes between the start of their lookback and the due time, among prints seen so far. A later tick can advance the clock without belonging inside the window. Check repeated timestamps at both edges, a reversed interval and non-positive prices.
* The [exit walk](../../crates/moon-tape-model/src/ticks/exit/line.rs) can record a trigger before a sale has a price. With `MarketAfterLatency`, a resting take can still fill before the stop order would arrive. Without a suitable later print the model can fall back to a previous one after entry. Searching across a gap can instead leave the exit unjudged and clear even the trigger timestamp.

[Scoring](../../crates/moon-tape-model/src/ticks/search/scoring.rs) distinguishes no entry, an entered trade still open at the horizon, an entry whose exit cannot be judged, and a realised result. An open estimate is separate from closed profit. An unjudged trade cannot be turned into a zero-profit close or valued at the last visible print.

## Sample

**A result with zero tapes complete.** One tape, strategies A and B, current settings and a proposed version. Both A results and only the current B result have arrived. [`figures`](../../crates/moon-ui-gpui/src/analytics/tuner/ticks/tapes/count.rs) can show A in both columns. `seen` still reports zero complete tapes. A refusal for the missing B run completes the replies and records a refusal. It does not turn the refused run into a trade. Without proposed changes only the current side is required.

[Expanding a coin](../../crates/moon-ui-gpui/src/analytics/tuner/ticks/tapes/tree.rs) exposes stretches in the same filtered set. Checking them changes which runs are requested. Compare opening and checking with identical rows on screen. A selection by time overlap can admit a stretch spanning midnight. Cutting it at midnight supplies different input history.

**A strategy disappeared.** [Conditions](../../crates/moon-ui-gpui/src/analytics/tuner/list/conditions.rs) use the displayed number. A rounded 1.23 and the raw 1.234 can give different equality answers. A dash means the measurement is missing. Zero is a measured value. [Profit and average order](../../crates/moon-ui-gpui/src/analytics/tuner/columns.rs) can use different units when profit is shown as a percentage. Compare with only numeric conditions cleared, keeping automatic and readiness filters. A background pass must be able to reach rows that currently lack its own result.

For [search cost](../../crates/moon-ui-gpui/src/analytics/tuner/ticks/estimate.rs), distinguish a point, an entry computation and exit trials that reuse that entry. The [search size](../../crates/moon-tape-model/src/ticks/search/size.rs), current sample and observed throughput all matter. A completed restart and a [cancelled partial pass](../../crates/moon-tape-model/src/threshold_search/handle.rs) must not contribute the same evidence. For a holdout, try ten valued trades in one strategy all closing at the same time. At 30% the [what-if report](channels.md#agent-requests) reserves three. [Coin picking](../../crates/moon-tape-model/src/coin_pick/mod.rs) splits per core and strategy and [keeps equal close times together](../../crates/moon-tape-model/src/threshold_search/mod.rs). With no time boundary it can have zero holdout trades.

## Apply

A suggestion can be scored on one selection, edited locally and sent to another. Before comparing the next real trade with that score, reconstruct **exactly which change each target received**.

* [`plan_slots`](../../crates/moon-ui-gpui/src/analytics/tuner/filter/wake.rs) can keep a five-minute filter in Delta3 on A and Delta2 on B. Blindly writing slot 2 can overwrite a different duration. The [editor](../../crates/moon-ui-gpui/src/analytics/tuner/filter/actions.rs) can warn about overwriting a type or dropping a requested filter when both slots are occupied. Clearing IgnoreDelta can activate a dormant fifteen-minute constraint in the untouched slot.
* [Time controls](../../crates/moon-ui-gpui/src/analytics/tuner/time/sliders.rs) express allowed entry times. A [calendar total](reports.md#time) grouped by exit cannot validate an entry schedule. Check a boundary minute, the next minute and a range that crosses midnight in the target clock.
* A shared coin editor shows the union. If A allows only BTC and B only ETH, removing BTC leaves ETH visible. [`apply_delta`](../../crates/moon-ui-gpui/src/analytics/tuner/coins/save.rs) subtracts BTC from each fresh list. A now has an empty whitelist, potentially lifting the restriction entirely. If A originally allowed both, it retains ETH. Trace **when** the list becomes final. In the path that prepares `per_target` from the replica before opening the dialog, [`send_bulk_changes`](../../crates/moon-ui-gpui/src/analytics/tuner/save.rs) checks the targets but sends those prepared lists. If another client adds ETH to A during confirmation, that addition can be lost. A later read helps only if the new value has reached the source being read.
* A proposed exclusion of BTC and ETH and the remaining proposal after removing BTC are different variants. The first score cannot establish the second. Check [pending changes](../../crates/moon-ui-gpui/src/analytics/tuner/coins/state.rs) and the evaluated list on the same sample.

At [save](../../crates/moon-ui-gpui/src/analytics/tuner/save.rs) follow current workspace, target core and ID, schema, formula identity and destination-specific old values. A historical record suffices to study a strategy without authorising a write. Follow [Apply](strategies.md#apply) to confirmation and the next eligible order. A working order can retain its old terms.
