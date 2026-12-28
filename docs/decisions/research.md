# Would a wider stop have kept the trade alive?

[Decision map](../DECISIONS.md) · [Recorded evidence](reports.md#picture) → **Reconstruction and search** → [Save](#apply) → [Next live order](strategies.md#apply)

Price recovered after the stop. Would a wider stop have kept the position alive? If so, could the account still have funded the next entry? The first question can be answered under explicit model assumptions. The second needs a common account and timeline. Adjacent report rows and independently scored tape jobs do not establish that.

| What you ask the terminal to do | What stays fixed | Where the answer can change |
|---|---|---|
| Exclude losing coins, hours or parameter ranges | Recorded entries, measurements and outcomes | [Filters and holdout](#training-and-holdout) can remove rows. They cannot add an entry the live strategy missed. |
| Test the exit of one trade | A reported deal, its history and the available market path | [Whose decision](#who-decided-to-sell) → [original verification](#did-the-model-reproduce-the-original) → [entry requirements](#when-a-checkbox-changes-the-sample) → [gaps](#where-a-gap-matters) |
| Change entry distance and look for new trades | Selected market stretches and model inputs | [Which strategies actually run](#why-adding-a-strategy-can-remove-a-run) → [units and warm-up](#what-the-library-receives) → [search cost and method](#how-much-work-will-the-search-do) → [scoring](#a-result-with-zero-tapes-complete) |
| Recover or share history | Venue, instrument and time | [What counts as coverage](#coverage) · [download and import](#what-a-download-actually-keeps) · [cleanup](#which-tapes-survive-cleanup) · [reuse](#what-count-can-reuse) |
| Put the result to work | The trader’s reviewed proposal | [Recommendation vs Save](#apply) · [schedule](#the-last-permitted-minute) · [per-target lists and formulas](#which-change-reaches-each-target) · [live bids](strategies.md#the-order-already-on-the-book) |

## Evidence

A bid rested under version A. B was recorded before it filled. The trader then moved the stop by hand and now sees C. Follow three independent decisions.

1. **Which settings?** `strategy_kinds_checked` takes the latest stored kind for the core and ID. `replay_row_with` looks up the fields at **entry**, here B, falling back to the earliest version in a gap and defaults for missing fields. The [version boundary](strategies.md#when-two-observers-disagree) dates neither actual application nor a later override.
2. **Which deals?** `read_traded` starts from visible closed rows in the close period. It needs millisecond stamps, a ReportUID or fallback record key and a strategy ID. Funding, liquidation, joined exits and a sale materially larger than the purchase drop out before model checks. Using a record number cannot make [an archive request](reports.md#identity) possible.
3. **Which consumer?** `read_deals` filters kind and exit reason. A missing kind, Manual, Alerts, Watcher and NewListing drop out. Tape badges use the broader read. A manually exited MoonShot can still mark a tape.

**Changing the type can change the past.** Save C as Manual under the same ID. Even with version B still on disk, the old MoonShot can disappear from replay and [stop protecting its tape](#which-tapes-survive-cleanup). A different supported kind can pair today's entry model with yesterday's fields. A [copy with a new ID](strategies.md#copy-or-move) leaves the original lookup alone.

### Who decided to sell?

A trader switches on [Panic](exits.md#panic) for one resting take. A limit replacement can record `Manual PanicSell`. A market sale first cancels that limit. If two of ten sell meanwhile, only eight go to market. Submission can give `StopLoss Market Sell`. If all ten sold, the reason can be `StopLoss (filled on cancel)` without a market order.

Neither of those last two labels starts with Manual. Verification can match the market reason to a stop or trailing protection. Trace when Panic was enabled to identify who acted. A stop price cut off mid-number in the reason can also mislead verification. Check the delimiter and original decimal precision.

The opposite is possible on a regular MoonShot. A [trigger from another strategy](strategies.md#when-an-unfilled-bid-can-sell-another-position) moves the take from 110 to 101 and it fills before Panic. The common replacement path can record `Manual Sell` below 95% of the original price. Moving the same take by hand to 109 can leave `Sell Price`. Both moves can stop further timed reductions. On these labels the automatic exit is excluded and the hand-edited one can pass.

`is_tunable` rules out reasons starting with Manual and the explicit `SellFromAssets` and `Global PanicSell` cases. This classification also reaches [desktop tape cleanup](#which-tapes-survive-cleanup) without repeating every replay test, such as sold versus bought quantity. Changing one reason can alter the next sample **and** the evidence available next month. A later verdict disagreeing with the model is a separate decision.

### Did the model reproduce the original?

Align UTC times with the first **own** [archived line](reports.md#where-was-the-order) of each role. Entry placement needs creation time and the earliest point within one second. A reply with other lines but no own entry can allow purchase price as a fallback. A wholly empty reply lacks that evidence. The displayed straight line can look identical.

**A verified stop and a simulated profit can agree on the rules.** A long at 100 has a resting take at 102. A trade prints at 102 without reaching our place in the queue. The market falls and our stop sells at 98.

* Verification starts at the actual purchase. `walk_held` prevents earlier prints from filling the limit through the reported close. It can confirm the stop and the preceding path of the working order.
* Running the same settings normally, `fill_on` counts a touch after the take reaches the book. It models no queue. The result can be a sale at 102. A verification hit establishes neither this fill nor the profit.

`fit_for_search` requires a matching exit and no explicit entry failure. An unchecked entry differs from a failed one. A stop with matching level and path but a timing miss can exclude a major loss. A nonzero timing allowance can admit that observed stop within tolerance. The default is zero. Changing a dependent field removes that evidence.

### When a checkbox changes the sample

A MoonShot bid sat for two minutes. The tape covers the position and its required margins but misses the earlier bid. Keep the same stored prints and compare these choices.

* With every entry parameter read by the current method locked and no corresponding V1 change, `entry_tape::wanted` can release the entry-history requirement. `held_sides` tests coverage from the fill separately from coverage from placement. Verification can proceed from the reported purchase.
* Unlock a relevant field or type a new value in V1 even while its search checkbox is clear. An entry model needing the earlier interval now lacks evidence. The changed requirement invalidates carried verdicts. Other modelled kinds need their own rules. A method that always takes the actual entry has no modelled order to check.
* Even with full entry coverage, changing `SellDelay`, entry, stop or delta modifiers can remove rows admitted only on the observed stop. `keeps_fact_stop` considers the varied fields and held V1 edits. Compare the admitted trade IDs **before** comparing money.

**Why is the trade missing even from Fact?** A buy at 100 and sale at 102 verified under B. C now asks for 105 and the tape reaches only 102. If the current baseline leaves the position open, the common comparison can drop it from both columns before trying V1’s take at 101. A profitable alternative cannot put the row back.

## Coverage

A missing address, an unanswered store, a recorded quiet interval, a gap inside the position and a short tail have different remedies. A [complete-looking picture](reports.md#how-far-did-recording-get) can still fail a model’s coverage test.

| What changed | Does another read help? |
|---|---|
| Only 20 seconds follow the recorded close and the minimum is one minute | Wait while extension is possible. [Recording](cores.md#when-a-tuner-edit-changes-recording-on-station) can already extend beyond that minimum. The station allows another 120 seconds to settle. With one-minute margin and minimum, check at three minutes after close. |
| The station answered but still lacks the tail | A settled answer can mark the deal unfillable. A disconnect cannot. With required earlier coverage, no internal gap and a passing verdict, those 20 seconds can now qualify with a short-tail warning. A different route, scope or station filing can reopen the decision. |
| A late crossing print appeared | [Recorder timing](reports.md#how-far-did-recording-get) determines whether it entered shared storage. A covered interval can skip later interior additions. Compare interior points and the [result already held](#what-count-can-reuse), even with identical endpoints. |
| A page ended inside a millisecond | The time cursor cannot address a third print at the same instant. Keep ties together, even if the first group exceeds the normal budget. Resume a deferred next piece at its own start. A later failure can leave earlier pieces filed. Check the [shared host limit](reports.md#how-far-did-recording-get). |
| A row passed verification but lost its in-memory tape | `retain_within_cap` takes whole eligible tapes from newest to oldest. A large one can be skipped while an older small one fits. Accuracy can still count the completed verdict. The comparison needs retained prints. Narrowing the sample can recover a loss without a download. |

**The same gap on two screens.** With Station configured, the tuner's automatic backfill can wait for it even when the exchange has the prints. A desktop [deal window](reports.md#how-opening-one-trade-changes-another-replay) can ask Station first and continue to a supported venue. `station_prefill` waits up to five seconds if the lead-in is missing. A gap only after entry need not delay the venue request. Opening the chart can thus supply data for a later tuning run while Station is down.

### Why could a longer recording change an earlier fill?

`infer_tick` considers positive adjacent differences over the supplied window. With 100 then 101, a target of 101.40 can round to 101. Add 101.10 after the real close and the inferred step can become 0.10. An earlier touch at 101 no longer suffices. Check the inferred tick before attributing a changed result to the extra trading time.

**When does rounding count as a move?** In replay let PriceDown reduce a long take at 100 by 0.3% of its current price each time, with tick 1 and a floor below 99. The first 99.70 rounds back to 100. No replacement, no added replacement lag. But `Line::place` keeps 99.70 for the next step, which reaches 99.4009 and sends 99. Now the next step starts at 99. Discarding every fractional step could keep the take at 100 forever.

### What the exit needs from before the fill

A long has a fixed take at 101. The first print after it reaches the book is 102. With a prevailing 100.20 on arrival the model treats the take as resting and fills at 101. With a prevailing 102 the take is already marketable and can fill at the first print of 102. These are replay decisions. An actual fill requires [execution evidence](reports.md#picture).

Before the entry fills, a valid print replaces the previous price for this line. Keep the latest one including ties at the fill and process the interval while the take travels. A stop based on an average can need earlier prints too. A ticker stop can instead use [an independently recorded bid or ask](market.md#what-price-did-the-stop-see), even when the drawn midpoint stayed flat. Test both consumers before shortening a tape.

**Same prices, different fast stop.** Buy at 100 with the original stop at 97. Test 99 instead. Two 10 ms dips to 98 are too brief for the duration rule but two consecutive volume-weighted readings below 99 can trigger. At 380 ms let the averaging window contain a nine-coin print at 100 and a one-coin dip at 98. At 460 ms let it contain two nine-coin prints at 100 and another one-coin dip.

The readings are 99.80 and about 99.895. The 102 take can still fill. Reverse the quantities and 98.20 and 98.36 can trigger the stop.

The initial verification reads quantities directly. `PackedTape` keeps quantity along with signed price and millisecond offset for subsequent columns, search, individual pictures and volume formulas. Dropping quantity would substitute the last 98 for both averages and could fire at 460 ms even on the small dips. With 100 ms latency and the next eligible sell print at 600 ms priced at 100, ten coins would lose 20 of modelled gross proceeds relative to the 102 take. The original 97 still verifies.

Packing affects admission too. At 12 bytes per print, 144 million bytes hold 12 million packed prints. Fractional milliseconds and overlong spans can require 24-byte records. A single out-of-range timestamp can change retention of **another row**. Within one search formula series can be shared by row and both window bounds. A cancelled search should release its inputs and a run without formulas needs no per-print cache work.

## Where a gap matters

The take was placed at second 6, the original −2% stop first watches at 36, data are missing from 20 to 30 and the take fills at 60. A deeper −3% stop with the same timing and trigger is still off throughout the gap. Enable it at 16 and the price could have crossed it and recovered unseen. The actual stop tells us nothing about that interval. Keep moving exits out of this comparison, then add one back.

Crossing the gap depends on what could have acted. A price-following rule, pending move or deferred adjustment can invalidate a comparison. An active stop farther away but faster can still fire first. TapeGap can combine several holes between covered trade endpoints into one uncertain interval, from the end of the first span to the start of the last. Even with no later print, `InGap` can be the answer. `OpenAtWindowEnd` means the simulation did not close by the horizon. Neither supplies a realised sale. Bulk search can reject a gapped deal before this individual walk.

* SellLevel needs a nonzero delay, positive lookback and positive move count. A negative delay can use the model's minimum step. With zero delay the local lookback preparation can be skipped, but EMA formulas may still need the same source bars. A long needs the high, a short the low. Suppose the known part of the last hour has a high of 120. A bar straddling its start with high 110 cannot raise that maximum. At 130 the side of the boundary that set it matters.
* Verification judges a history shortfall only through the earlier of archived fill and reported close, or close without that fill. A variant open at a later adjustment can become unjudgeable. SellLevel and PumpMove ask for extremes through the due time among prints already seen. A later tick can advance the clock without belonging to that window. Check equal timestamps at both edges, a reversed interval and invalid prices.
* With `MarketAfterLatency` a resting take can fill after the trigger but before the stop order would arrive. Without a suitable later print the model can fall back to an earlier one after entry. If the search crosses the gap it can clear even the trigger timestamp. Scoring must distinguish no entry, an entered trade with an unknown exit, a trade known to remain open and a realised outcome.

**What is the open position worth?** On a whole tape, buy ten at 100, sell four at 101 and mark the remaining six at 97. The displayed column separates open trades. The search can use (4 × 101 + 6 × 97) / 10 = 98.6, or −14 before costs on a linear market. It includes costs on both sides. Excluding the remainder could reward simply waiting out a loss. This estimate records no sale of six at 97. An unjudgeable gap cannot be valued this way.

## Which market reaches the backtest?

### Three different boundaries

The selected period, the retained data and the interval in which the strategy can trade are different boundaries. Suppose one tape spans 23:55–00:10.

| Action | What can happen before midnight? |
|---|---|
| Choose Today | `tapes_of` selects overlapping stretches without clipping them. An entry at 23:58 can count. |
| Save a collection covering 00:02–00:05 | Earlier prints can warm the run. `TapeTask::trade` restricts trading to the cut. Prints stop at 00:05. A [venue delta](#what-did-the-model-know-then) can still come from later in the parent tape. A gesture over a gap can create several stretches. |
| Keep the collection through cleanup | The collection also protects ten minutes before the cut wherever held. That can preserve 23:58 without admitting a trade there. A saved condition selects again from available data and protects no prints by itself. |

### Why adding a strategy can remove a run

Keep one Bybit tape selected through a collection. Strategy A comes from Binance. Now add B from Bybit. Assume both strategies accept the coin.

| Selected strategies | Which run on this Bybit tape? | Which execution assumptions? |
|---|---|---|
| A alone | A, because Bybit is foreign to every selected strategy | Bybit defaults for costs and booked spend. The time offset and round-trip estimate can still come from A’s core. |
| A and B | B only, because Bybit is now a home venue | B’s core can supply its own observed terms if usable. A stops contributing even though still checked. |

`TapesState::plays_on` first tests membership in the **union** of home venues. A third venue outside that union gets both strategies. The default list uses selected strategies’ venues, then the window’s core scope, then all. A manual venue choice is remembered alongside the set it was made against. A different home set can suspend that choice. A collection or explicit venue filter can expose foreign markets.

**Check, highlight and hide have different effects.** `work_out` applies venue, coin, badge kind and required history before selecting checked, available stretches to play. It hides stretches with no simulated entries **after** constructing that list. A collapsed or idle coin can still contribute to the next run. Expanding the row lets the trader uncheck individual stretches. A refusal differs from a quiet successful answer.

The general save action uses checked rows unless several are highlighted. A row action can take the highlighted set containing that row or the addressed row alone. A single highlight on ETH while only BTC is checked can therefore save different files depending on the button. See `meant_places` and `meant_by`.

### What a download actually keeps

**Scanned, stored and named are separate facts.** An exchange archive can be read in full and yield no qualifying stretch. Progress must still advance. Conversely an interruption after filing prints can leave data in the store before collection membership catches up. Closing Analytics or the download window does not cancel a job owned by the backend. A running job found after process restart can appear paused.

* The download verifies a file before admitting its staged prints. With known units it feeds five-minute candles from the full stream **before** selection. A downloaded day can therefore improve warm-up while adding no tradable tapes. With no contract size a price-only job can retain raw prints without supplying those candles. A turnover condition needs the conversion.
* `Cutter` looks backward from each print. Requested shot directions and range are alternatives. The selected movement still needs the requested turnover and burst conditions. A lower turnover bound can already pass in an incomplete window. An upper bound needs the whole interval. For an upper shot limit of 3%, a fall from 100 through 98 to 95 can qualify at 98 on the way down. Returning to 98 while the deeper move remains in the lookback cannot. The earlier decision never sees tomorrow’s low.
* A real gap ends a run and resets price history. Splitting an otherwise continuous file into chunks must preserve it. `end_run` can commit the scanned interval even where nothing passed. Retrying a conditional job needs enough surrounding history to recompute selection. Resuming mechanically at the last stored print can miss a qualifying move spanning the interruption.
* A file preview writes nothing. With a bare chart the exchange and time zone can require an answer. `share::put` checks overlap and missing size first. Insufficient room under the ceiling rejects the import before writing. After admission a stop or an individual failure can leave earlier files installed. The result holds cleanup off until the application records the collection. A file can fill missing time without replacing [an already covered interval](reports.md#how-opening-one-trade-changes-another-replay).
* A whole five-minute bucket in a terminal recording or archive can seed a missing candle, even a quiet one with a known preceding price. A saved bot chart or cut fragment cannot certify that silence. Two imports showing the same visible prices can supply different [warm-up data](#what-the-library-receives).

### Which tapes survive cleanup?

**On desktop**, a report trade and a saved collection can claim the same minutes. Removing one releases only the parts for which no other claim remains. Hide collection A and its download pauses in the same transaction. B can protect the overlap. Hide B too and neither protects it. Restoring A can bring back its coordinates but cannot recreate deleted prints or resume its job automatically. An unreadable collection database cannot justify deleting everything.

**Why can forgetting a strategy cost an old trade its replay?** The desktop cleanup path uses [kind and exit reason](#who-decided-to-sell), including eligible [hidden rows](reports.md#same-last-record-three-results). [Forget](strategies.md#restore-the-settings-or-the-identity) can erase the last version supplying a strategy's kind. The report can survive while its claim on the tape disappears.

**Which market stays?** Cleanup asks the live catalogue for a route. For an unresolved coin `build_keep` protects plausible prefixes and reserves its interval on every opaque market. An unresolved AC trade can protect its minutes on ACEUSDT and `@107`. Once the catalogue identifies AC exactly, those other minutes can lose that protection. If live and persisted clock offsets disagree, both windows can be retained.

Settings uses narrower spellings to count deals with tape and counts **any** overlap. That count can rise while no additional trade can be verified.

**Station makes a different decision.** At a fresh start [its list of trades](runtime.md#can-an-offline-core-keep-the-disk-full) omits hidden rows. For a listed trade `tuner_can_replay` checks usable millisecond entry and close times. A visible `Manual Sell` with both stamps can qualify here even with tuner-only retention. A live real close can protect its interval directly. Age, overlaps and live windows can still keep prints even if a row is missing.

The candle store consults saved intervals and existing print coverage. It protects minute and five-minute data for the instrument and BTC on that venue, reaching back 25 hours and ten minutes from the relevant span. A BTC candle can thus remain useful with no BTC position. This decision can precede the same startup’s trade cleanup. Removed prints can leave candles until a later pass. A smaller logical store can also occupy the same disk space until [compaction](reports.md#why-deleted-history-can-return).

### What the library receives

A whole-tape job combines strategy settings, variant, instrument, retained interval and permitted trading interval. The library receives a prepared input. Report fills can help calibrate terms or mark trades for later comparison. A Telegram or news signal cannot be reconstructed from market prints.

**Quantity.** `part_in_coins` decides units using the original span before cutting out the requested times. Core and saved-file inputs supply coins. Venue quantities may count contracts. A linear conversion multiplies by coins per contract. On an inverse contract worth 100 USD, two contracts at 50,000 become 0.004 coins. The quarterly library input converts back to two contracts and uses unit steps. Feeding 0.004 as a count of contracts would change how much could fill.

Older Station spans can need inference. With a linear contract and step both 0.01, three positive integer prints can support a contract reading while an isolated one may be ambiguous. Cutting first changes the evidence. For Gate Futures `worth_by_tapes` can use repeated consistent lot observations if no core supplies them. An unresolved size can refuse the run even when the chart has prices.

**Warm-up.** `TapeRun::new` starts preparation at the five-minute boundary at or before tape start. A first real print at 12:03 can be preceded by a synthetic 12:00 buy of 0.001 at the preceding candle’s close if it ended there, otherwise at the first real price. This seed is no observed trade. An unanswered candle store can refuse the job. Fewer than 300 closed five-minute bars can instead leave a short-history remark. The BTC request also reaches along the tape. A core may identify its exchange before its BTC listing arrives.

**Ticker.** `tells_ticker` requests the recorded track on Gate, Hyperliquid and OKX. The library receives midpoint observations with print-based samples filling holes when a track is available. [Individual exit replay](market.md#what-price-did-the-stop-see) can use separate bid and ask. A matching chart line does not imply matching stop inputs.

### What did the model know then?

**A short cut can still look ahead.** Keep 12:02–12:05 of an ETH tape spanning 12:00–12:10. At 12:03 the only possible veto is a +2% market-delta ceiling (`Delta_Market_Max`). The first recorded delta on this venue in the parent interval is +4%, from a reported trade on another coin entered at 12:08. It blocks the entry.

`marked` collects venue deltas at entry from report trades, even for coins without tapes. `TapeFacts` selects those observations over the **parent** tape. `held_through` extends the first value back to the start, even from beyond the cut. A +1% observation at 12:01 would let the same entry through. Splitting [training and holdout](#training-and-holdout) by trading times cannot make that first +4% knowable at 12:03. Individual replay can instead carry the trade's recorded delta throughout.

**BTC path.** A rising or flat candle supplies synthetic open, low, high, close. A falling candle supplies open, high, low, close. The points occur at quarter-interval steps, so even the close can appear before the candle actually ended. One available minute can suppress the five-minute bar for that whole interval and lose an extreme from a different missing minute. OHLC does not establish which extreme came first.

**Costs and capital.** `Ground::tasks` can learn costs and a notional-to-spend ratio from suitable trades of the home core, including other strategies. Elsewhere expect venue defaults. The library uses a large starting balance, leverage one for whole tapes and delays from a measured round trip, a MoonShot estimate or defaults. Percentage scoring still uses the assumed booked spend. For ten bought at 100 and sold at 101, net 9 implies a cost of 1. Holding that entry and cost fixed, 102 gives 19. These assumptions cannot establish whether the account could fund overlapping trades.

### What a trust score verifies

A badge can count a trade whose **entry or close** lies on a tape. `own_trades` requires the selected strategy and core, **both** endpoints inside the played part, and counts each eligible trade once. A check on a real deal needs one continuous span, even when the two ends suffice for a picture. It uses settings at entry and can use the recorded leverage and the core’s offset at that entry. The whole-tape profile instead takes its offset at tape start. Check a clock change between them.

`places` groups nearby actual entries by core, strategy, coin and direction. For a grid, nearby legs are assigned by the order in which prices would be met, higher first for longs and lower first for shorts. A lone entry can choose by price proximity among nearby candidates.

`repeats` then allows 1.5 seconds on entry, two seconds on exit and 0.3 percentage points of directional movement from each entry. Long 100 → 101 and 110 → 111.1 both give 1%. Such a match establishes neither equal prices nor exchange queue position. New simulated entries have no corresponding execution to verify.

## Sample

### Training and holdout

Before accepting a higher result compare **membership, time and units**. A [current-rate conversion](reports.md#which-rate-reaches-the-result) can change which coin looks worth excluding. A sum of percentage returns can have the opposite sign to the monetary result. An apparent improvement can come entirely from dropping unavailable rows.

| Choice | What the split actually compares |
|---|---|
| Ten trades of one strategy all close together | A 30% [what-if report](channels.md#agent-requests) can reserve three. Batch coin picking groups by core and strategy and excludes funding and unvalued rows. `train_split` moves to a change in close time, looking forward first, then back. Without a boundary it can reserve zero. |
| Individual replay | `purged_train` excludes training reads extending past the earliest validation input. If validation starts reading at 12:00:30, a trade closed at 12:00 with 60 seconds of alternative exit time is too late. An end exactly at 12:00:30 survives. The first validation **close** need not own the earliest read. |
| Whole tapes | The overlap test uses trading intervals. Their warm-up may overlap. The task can still read older candles and [import a later delta](#what-did-the-model-know-then). |

**Which clock orders the sample?** A at UTC+3 closes from 10:00 to 10:19 UTC. B at UTC closes from 11:00 to 11:19. Coin and threshold searches comparing raw closes put B’s 11 before A’s 13. A pooled half split can train on the later group.

Time selection instead orders by UTC close but checks [placement minutes on the core clock](#the-last-permitted-minute). Repeat with both cores on UTC. A display-zone change cannot repair the ordering. With 20 eligible trades per core a pooled half split can meet a 20-trade holdout minimum while per-strategy batches have ten each.

**Can a holdout row change the search before scoring?** A MoonShot report contains only spikes that reached its entries. Moving closer can add weaker spikes absent from this sample.

With the corridor restriction enabled, keep the near edge fixed and modifiers off. Training rows allowed a far edge of 2%, today’s strategy uses 3% and the proposal uses 2.5%. A retained holdout row at 3% can reject that proposal because `CorridorGuard` sees all kept rows. Training profit still uses only the training subset. Whole-tape search can model new entries and omits this restriction.

**Twenty jobs, Search disabled.** Count can run ten tape stretches against two strategies. The Backtest search buttons require twenty stretches. `search_too_few` counts market samples, while [work estimates](#how-much-work-will-the-search-do) count strategy runs. Adding a strategy supplies no new history.

### What Count can reuse

On Backtest, Count works by tape, strategy and side of the comparison. Change only V1 and the current side may be reusable. A cached cell needs the matching settings signature **and** terms. A missing candle-store response or unresolved contract size makes `Cell::stands` false. Short but usable history can leave a reusable result. The five-minute history job marks affected stretches stale, including a cut whose start lies inside the changed parent tape.

* **An exit edit appears to add an entry.** Count Current, then reload after the [earlier +1% observation](#what-did-the-model-know-then) arrives. With unchanged job keys, settings and costs, Count can reuse Current while calculating the edited V1 with the new delta. Different inputs alone can explain the new entry. Changed terms invalidate both sides.
* `is_behind_store` looks for actual removals on listed intervals. An unrelated market can let the page advance its cleanup cursor without reloading. A cleanup touching a counted tape can invalidate the count even if the strategy is identical.
* A count can notice loss before or after its batches. The idle page checks on return and then at intervals of at least five minutes while eligible. A completed current count can be scheduled again after a reload. A stopped partial count keeps settled answers without requiring automatic continuation. A deferred count rechecks the selected set and V1 after loading.
* Individual Entry/Exit replay uses a different decision. `ReloadKey` includes scope, period, model, sample requirements, refusal revision, tape revision and routing. A settled miss can be reused only while its address, eligibility and short-tail decision still agree. Seeing new prints in a [deal window](reports.md#how-opening-one-trade-changes-another-replay) alone cannot certify that an old scored result used them.

### A result with zero tapes complete

One tape, strategies A and B, current and V1. Suppose current B was cached. Both A replies arrive while V1 for B remains outstanding.

| State | Column results | Completed tapes |
|---|---|---|
| A answered, B waiting for V1 | Both columns include A. Current B waits for its pair. | 0 of 1 |
| V1 for B refuses | Current B can now contribute. V1 shows a refusal for B. | 1 of 1, with one refusal |
| V1 for B returns no trades | The answer can represent no entry or explicit exclusion by a list. | 1 of 1. Any current entry suffices for a tape with entries. |

Without changes only current is required. `figures` uses complete pairs. `seen` waits for every scheduled run on a tape and counts refusals on either side once. Worker progress counts jobs, so it can already move before the next partial summary. Batches can refresh that summary after 250 ms. Completion publishes one even when faster.

**Which order matters?** Stable exit-time order determines drawdown, including [ties](reports.md#five-closes-and-three-drawdowns). The first refusal follows job order with current taking priority. Shared remarks require multiple successful listed current runs and matching occurrence counts. The worst outcome is one trade. Removing the best market subtracts all of that market’s closed results on that venue. With only one market this measure is absent.

A comparison row can contain an actual trade and two simulated trades for the same strategy. Preserve the record key for the actual trade, and side, tape start and trade index for a simulation. Reordering the virtual list must not retarget a click by stale index. A click on the number chooses that trade. A click on the row can retain the previous column. When rebuilding, retain the selection or a visible neighbour from the old row. Switching to the real trade must retire simulated lines.

### Which strategies disappeared?

Numeric conditions use displayed precision. Raw 1.234 displayed as 1.23 can pass equality to 1.23. A dash differs from measured zero. Profit and average order can use different units. Percentage profit can coexist with averages in USDC and USDT. Clear only numeric conditions when checking the denominator, retaining Auto and readiness filters. A background pass has to reach rows still lacking its own result.

The threshold search has a separate missing-value rule. Equal edges take the last eligible bin. Below the minimum is a separate state. A missing detect measurement can go to the top bin so it survives a minimum-only test. Keep that convention separate from a missing numeric schema default, which resolves to zero even for UInt64. A malformed number supplies no default.

For a batch of 450 with 120 matching the current view, progress can reach 450/450 while findings describe 120. Count selected strategies by available keys, excluding a hidden core. Distinguish loading without a snapshot, an empty answer and a nonempty answer filtered to zero.

Collapsing the table can save layout but must preserve station replies, earlier downloads and open settings. Recheck tail age, refusal changes and sorting on return. A late histogram must match its request. A coin search with no hits does not shorten the working blacklist used to explain coins without trades. Missing coverage and known zero coverage also need different counts.

### How much work will the search do?

**The work estimate can change the answer.** When Backtest varies both entry and exit, `search_over` estimates points × training jobs. Up to 60,000 it can optimise exits inside each entry trial. Above that it searches the fields together. Adding a strategy on the same tapes can change which combinations get tried.

The tooltip takes a percentage of jobs and rounds down. Launch uses `train_len`, which keeps equal end times together before overlap removal. Near the threshold the tooltip can describe a different search. A known grid can have no eligible starts. Recheck the estimate after a row matures or the measured throughput changes.

Advanced search can unlock at eight logical processors with only six workers, five for search and one for the column. A cancelled partial pass and a completed restart provide different timing evidence.

With no nonblank variant edits, skip building a field set. With edits but an empty grid, keep them until the grid can identify unknown fields.

### When is a completed pick stale?

A changed blacklist can invalidate a completed coin pick before another close arrives. `SampleSnapshot::materially_changed` compares the whole starting sample before holdout. Within the same UTC end day it needs five more trades and at least 5% growth. Five on 100 qualifies, five on 200 does not. A later UTC end day can trigger the warning without a trade. A calendar preset can also shift with the [display zone](reports.md#time).

Dragging and releasing a range handle can change the period. Clicking without movement should preserve the result. Leaving the coin axis can stop outstanding work while preserving a completed selection. A late reply must not stop the replacement batch.

A requested report snapshot can keep its captured rows, period, core information and model when the page changes, but delivery still belongs to the requesting window. A saved file can outlive that window. Compare a cancelled picker with a failed one before treating absence as the user's choice.

## Apply

Stopping a search can preserve the best point found. Cancelling discards it. V1 remains an editable proposal. Where a strategy change preserves V1, distinguish the last search on A from the current destination B. Editing V1 can invalidate the comparison.

**Ahead on holdout, still advised against applying.** V1 beats the baseline by 6. One strategy on one tape contributed 8 from two gains of 4. Remove that **job** and the gain becomes −2. `checked_verdict` can withdraw the recommendation even when removing either gain alone leaves +2. The warning still allows confirmation. Save checks [targets and proposed changes](#what-changes-while-the-confirmation-is-open) again.

### The last permitted minute

A profitable order was placed at 12:15:30 and a losing one at 12:40:30. Time selection can isolate minute 15. It uses the placement minute on the core clock when usable, falling back to purchase then close. A calendar grouped by close cannot verify this schedule. The internal selection includes both endpoint minutes. The live rule compares fractional times with strict bounds and treats equal endpoints as wrapping.

| WorkingTime field | Inclusive minute interpretation | Effect of sending those literal endpoints |
|---|---|---|
| `15-15` | Only minute 15 | Both example orders can pass because almost the whole hour is inside the wrapping test |
| `15-20` | Through minute 20 | 12:19:30 passes, 12:20:30 fails |

`TimeWindow::field_bounds` writes the end **after** the last selected minute. Minute 15 becomes `15-16`, minute 59 becomes `59-0`. Sunday through 23:58 ends at `7.23:59` and through 23:59 at `7`. An existing saved equal-endpoint string does not reveal its author's intention. Compare a fractional minute with the exact boundary. A working MoonShot can have the time condition checked again while waiting on the exchange.

With one target a changed schedule normally turns IgnoreTime off, subject to the explicit choice. A group write uses `changes_forced`. Any supplied window clears **both** IgnoreTime and IgnoreFilters. Blank fields are skipped. Writing hours alone can leave a prior weekday restriction in force and reactivate funding restrictions. The preview can name those surviving windows per target. Compare the whole resulting schedule, including untouched fields.

### Which change reaches each target?

**Can read A and B, can write only A.** Auto Overview can analyse A in the active group together with B outside it. A joint write cannot silently narrow to A. A legacy ID without a core could instead expand to several matching rows. `write_source` requires an authorised Ready core, a current list and schema and that particular ID. `checked_targets` validates the whole preparation before submission. B can block the joint write here.

### What changes while the confirmation is open?

| Proposal | Prepared for the preview | Checked at confirmation |
|---|---|---|
| Five-minute threshold | `plan_slots` can keep Delta3 on A and Delta2 on B. Matching periods have priority, then unused slots, then replacements with warnings. Too many requests can leave a filter out. | Field presence and type are checked again. The stored per-target changes already name their slots. Rechecking the schema cannot detect that another writer repurposed a slot meanwhile. Clearing IgnoreDelta can activate a dormant fifteen-minute rule too. |
| Number in a sell formula | The position identifies a number only within the same `SellByCustomEMA` expression. | `target_changes` reads the formula again and can refuse a changed basis. For ordinary numeric bounds compare an integer field with a threshold of 87.4 and a fractional field of 0.00567. `fmt_bound` falls back to full precision if compact text fails a round trip. Explicit zero can disable a bound. |
| Blacklist or whitelist | The editor shows a union, but stores additions and removals. The preview records which fields would become empty on **each** target. | `PendingDelta::apply_to` applies the changes to the fresh row including open edits. A pending [coin-menu blacklist](strategies.md#what-undo-can-remove) takes precedence for that list. A newly empty field outside the preview cancels preparation. A remote edit still in flight is invisible. |

A allows BTC and ETH, B allows only ETH. Remove BTC. Both should retain ETH. Now let another client remove ETH from A before confirmation. The proposal would clear A entirely. On a full core an empty whitelist can admit BTC or SOL subject to other filters. A nonempty whitelist matching nothing in the sample gives zero trades. Seeing ETH in the shared editor cannot distinguish the two outcomes. BTC and BTC_0626 also need separate checks. Removing a literal token cannot cancel a remaining `BT*` mask.

**Does the adopted list still have the advertised result?** BTC lost 50, ETH earned 10 and the rest earned 10. Excluding BTC and ETH yields +10 instead of −30. Remove BTC from the proposed exclusions and the result is −40. Recompute for the remaining tokens. An excluded suggestion can stay visible for Undo while Copy uses the active list.

### Did the core accept the proposal?

`send_bulk_changes` groups prepared edits by core and records an independent cursor for each core and ID that accepted submission. One failure can coexist with success elsewhere. Check [the corresponding echo](strategies.md#which-edit-came-back) for adjustments, timeouts and later supersession. A historical row alone cannot authorise a write.

**Save a copy** accepts one target. It starts from the live row, overlays pending fields, the queued menu blacklist and the proposal in that order, picks a free name and asks for a new unchecked ID at the root with the source as insertion anchor. A [folder copy](strategies.md#copy-or-move) has different check behaviour. Neither tuner action requests a refresh of working bids.

Check accepted fields, participating strategies and the **next eligible order**. An old position can retain its earlier stop.
