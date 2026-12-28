# Which trades would a change have made?

[Decision map](../DECISIONS.md)

Filtering a [report](reports.md) can remove past entries. Replaying a deal can test a different exit against the market around that entry. Moving a MoonShot bid closer can also catch weaker dips absent from the report. Finding those entries requires a run over market history. Independent runs cannot tell whether the account could have funded overlapping positions.

## Why changing a strategy can change its past

`replay_row_with` looks up settings at the fill. A bid placed earlier may have used different settings, and a later manual stop move leaves no trace in that lookup. In a gap between versions the earliest stored version can supply the fields. The entry model comes from the latest known kind for that core and ID. Changing kind under the same ID can pair a new model with old fields or remove the trade from tuning altogether.

The reason for selling also controls admission. A trader's [Panic](exits.md) can leave a manual reason on a limit replacement. A market exit can instead record a stop, even if the take filled during cancellation. `is_tunable` uses those labels. An admitted row alone cannot tell who decided to sell.

## How a verified loss becomes a simulated win

Suppose the market touches the resting take, trades too little to reach the trader in the queue, then falls through the stop. Verification starts from the actual purchase. `walk_held` suppresses earlier limit fills through the reported close so it can check the path to that stop. Ordinary replay can fill on a touch once the order reaches the book. The same settings can now show a profit. Only [execution evidence](reports.md) can settle the real fill.

A take can arrive marketable or start out resting. The price already in force can change what the model pays on the first subsequent trade. History before the fill can also enter a stop average, and quantity can decide whether a brief dip moves it enough. A ticker stop reads a [separate price history](market.md). Extending the tape after the actual close can even change an earlier target because `infer_tick` estimates the price grid from the supplied trades.

## Why did the losing trade leave the comparison?

An exit can be tested from the reported fill even when recording missed the long wait for a bid. For MoonShot, unlocking a relevant entry field or supplying a fixed V1 edit can make that earlier history necessary. `entry_tape::wanted` applies across the process, so another Analytics window can change the requirement. A trade admitted only because the reported stop resolves a timing mismatch can drop out when an edit changes that stop.

A short recording after the close can qualify once no source can extend it. Losing the connection to Station does not establish that. A gap during the position is different. Even a deeper stop might have fired unseen if it started watching sooner. The Entry/Exit comparison excludes gapped deals in `fit_with`.

The individual model can return `InGap` when an exit was possible inside a hole. `open_metric_at_tape_end` can still estimate the position at the last trade, just as for one still open at the end. That estimate sits outside realised profit. It cannot establish that the position survived. Missing history for a required SellLevel calculation can instead leave a fill with no exit or estimate.

## Which tape survives cleanup?

Desktop cleanup uses strategy kind and exit reason even for hidden rows. Forgetting the last version can leave the report intact while releasing its tape. A saved collection can protect overlapping minutes independently. A saved condition only selects again from what remains. Station's fresh listing omits hidden rows, but its tuner check uses millisecond timestamps and can keep a manual sale.

For a delisted coin the tuner can match `unlisted_spellings` to stored history on the same venue and DEX. An interval on another day can establish a name without covering this trade. While a name is unresolved, `build_keep` can protect several plausible markets, including opaque symbols. Losing a catalogue by disconnecting a core can therefore **increase** the amount retained.

Startup cleanup on the PC can run before Station returns missing strategy versions. By the time their type is known again the prints can be gone. Explicitly forgetting a strategy also sets a local cutoff for later merges. Removing the last claim can free database pages without returning space to the disk until compaction succeeds.

## Why adding a strategy can remove a run

`tapes_of` selects whole stretches intersecting the period. A collection cut limits when the strategy can trade while earlier prices can still initialise it. Even quantity can depend on the original stretch. Older Station recordings may need several trades to distinguish coins from contracts. Cutting first can remove that evidence.

On a venue foreign to every selected strategy, `plays_on` admits them all. Add a strategy from that venue and only its home strategies run there. Their own core's trades can supply costs, even from other strategies. Foreign runs can use venue defaults while retaining the source core's latency estimate.

## What could the model know at entry?

A cut truncates the trade tape, but `TapeFacts` takes exchange deltas from entries across the parent tape, including other coins. `held_through` extends the first observation back to the start. A trade **after the cut** can therefore veto an earlier entry. This leaks future information even with separate trading periods for training and validation.

Count can reuse Current while rerunning V1. The reuse check compares settings and trading terms. If the same tape acquires a different first delta between runs, an exit edit can appear to create an entry.

Individual replay excludes training reads extending into validation. Yet a retained validation trade can still rule out a nearer MoonShot bid through `CorridorGuard`. Past fills say little about the extra dips a nearer bid would catch. This restriction changes which settings compete before the comparison of profits.

## What reaches live trading?

Time selection uses placement on the core clock when available, falling back to entry then close. `TimeWindow::field_bounds` advances the end past the last selected minute. Equal endpoints on the core wrap around and could admit almost the whole hour. A bulk schedule clears IgnoreTime and IgnoreFilters but leaves blank fields untouched. An old weekday or funding restriction can start blocking entries again.

The [workspace](workspace.md) can admit cores for analysis that cannot receive an edit. `checked_targets` checks the whole selection before dispatch. Each strategy gets list changes against its own latest available values. A removal that would unexpectedly empty a whitelist stops preparation because an empty whitelist can admit more coins.

After dispatch one core can accept while another refuses. Follow [each strategy's reply](strategies.md) and the next eligible order. Saving V1 leaves existing bids without an explicit refresh, and a position can retain its earlier stop.
