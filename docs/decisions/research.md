# Would a wider stop have kept the trade alive?

[Decision map](../DECISIONS.md) · [Recorded evidence](reports.md#picture) → **Reconstruction and search** → [Save](#apply) → [Next live order](strategies.md#apply)

[Exit reason](#who-decided-to-sell) · [Coverage](#coverage) · [Gaps](#where-a-gap-matters) · [Model inputs](#what-did-the-model-know-then) · [Holdout](#training-and-holdout) · [Progress](#a-result-with-zero-tapes-complete) · [Hours](#the-last-permitted-minute) · [Write back](#which-change-reaches-each-target)

The market recovered after the actual stop. Could the position have survived until then? If it did, would the account still have been free to enter the next trade? Choose the calculation before interpreting the answer.

| Calculation | What stays fixed | What can change |
|---|---|---|
| Filter an observed sample | Actual entries, recorded features and outcomes | Some trades disappear. Missed entries cannot appear. |
| Replay one deal | A reported trade and its surrounding evidence | The exit and, for a supported entry model, the entry. Adjacent rows remain independent. |
| Run a strategy on tapes | Selected stretches and model inputs | Entirely different entries or none. Check the state shared between runs before inferring simultaneous exposure. |

## Evidence

A bid was placed under version A. B was recorded before it filled. The trader later moved the stop by hand and now sees C. The selector can recognise the strategy kind from current or last known data for the core and ID. Replay fields look for a covering version at **entry**, here B. In a gap `load_raw_json_at` can fall back to the earliest record. With no history model defaults can remain. A new strategy run can use C. Neither the local observation time nor the [version boundary](strategies.md#history) establishes when the core applied an edit or what was subsequently changed on that order.

Follow visible closed rows selected by close period. Missing millisecond stamps, no report or fallback record key, missing strategy ID, funding, liquidation, joined exits and a sale materially larger than the purchase can remove a row before judging any model. Scope also checks kind and sale reason. Manual, Alerts and Watcher containers and an unmodelled NewListing do not become reproducible merely because they have a strategy ID. Check **which trades** survived in each column.

### Who decided to sell?

A trader switches on [Panic](exits.md#panic) for one resting take. A limit replacement can record `Manual PanicSell`, excluded from tuning. With a supported market exit, cancellation comes first. If two of ten sell while cancellation is underway, only eight go to market. Accepted submission can give `StopLoss Market Sell`. If all ten sell during cancellation the reason can be `StopLoss (filled on cancel)` without a new market order. Neither reason starts with Manual. Verification can match the market reason to either a stop or trailing protection. The time Panic was enabled is better evidence of who acted. Global PanicSell is excluded separately. For prices embedded in a reason, compare a delimited number with a prefix cut off at the end of the text. Keep the original decimal precision when deciding whether a stated stop is accurate enough to verify.

The opposite is possible on a regular MoonShot. A key from another strategy moves the take from 110 to 101 and it fills before panic. The common replacement path can record `Manual Sell` below 95% of the original price. Moving the same take by hand to 109 can leave `Sell Price`. Both moves can stop further timed reductions. With everything else equal the automatic exit is excluded and the hand-edited exit can pass.

The same reason test reaches tape ownership and cleanup. The move to 101 alone cannot protect its ticks. The ownership check shares the kind and reason filter without repeating every eligibility test, such as sold quantity versus bought quantity. Even a [hidden close](reports.md#same-last-record-three-results) can protect its interval. Another eligible deal or a [visible collection](#which-market-reaches-the-backtest) can protect overlapping time. Change a reason filter and check both the next sample and what remains recoverable after cleanup. A model mismatch later in the process is a separate decision.

### Did the model reproduce the original?

Align the UTC trade times with coverage and the first **own** [archived line](reports.md#picture) of each role. Entry placement needs creation time. Its earliest line point must be within one second. An archive with lines but no own entry line can allow the purchase price as a fallback. An entirely empty answer does not give that evidence. The same straight line can be drawn for both.

The exit check starts from the actual purchase to isolate it from entry error. Ordinary search admission needs a matching exit and no explicit entry failure. An unchecked entry differs from a failed one. A stop with matching path and level but a timing miss can otherwise exclude a large loss. A nonzero timing allowance can admit the observed stop within tolerance. The default allowance is zero. Changing a dependent field removes the basis for using that observation and can change the comparison sample itself.

**Why is the trade missing even from Fact?** The original buy at 100 and sale at 102 verified with entry-time settings. Today's strategy asks for 105 and the tape reaches only 102. The current baseline leaves the position open. The common comparison can drop it from both columns before trying V1's take at 101. A profitable alternative on that path cannot bring the row back into the comparison.

## Coverage

A missing market address, an unanswered read, a recorded quiet stretch, a gap during the position and too little history after the exit require different decisions. Check admission, readiness and the expiry boundary before requesting another download.

* **After the close.** With 20 seconds in hand and a one-minute minimum, wait while extension is possible. The station decision allows the greater of margin and minimum plus 120 seconds. If both are one minute, check again three minutes after close. A successful answer still short can record that this deal cannot be extended. A disconnect cannot. With pre-close coverage, no internal gap and a good verdict, those same 20 seconds may now qualify with a short-tail warning. Changed station coverage or scope can reopen the question.
* **Before the close.** More history can change even an earlier price. Inferring the price step considers the smallest positive adjacent difference over the read window. With only 100 and 101, a calculated 101.40 target can round to 101. Add 101.10 after the actual close. The inferred step becomes 0.10 and the earlier touch at 101 no longer suffices.
* **Recording.** A print stamped 12:00:05 arriving at 12:00:12 can join a [station batch](reports.md#how-far-did-recording-get) filed through 12:00:02. It is late once filing reaches its own timestamp. Filing can also skip interiors of covered intervals. Compare the crossing print even when the endpoints agree. [Opening a deal](reports.md#how-opening-one-trade-changes-another-replay), automatic recovery and a collection download may help one another via shared storage. They have separate completion states. Local filing need not invalidate a previously scored row.
* **At a page boundary.** The station and reader resume by time. There is no address for the third print within one millisecond. Keep equal timestamps together even if the first group exceeds the normal page budget. If the next piece cannot start on that page, resume at its start. Earlier pieces may already be filed when a later request fails. Check the shared host limit as well as the queue.
* **In memory.** Retention walks from newest to oldest. An entire oversized tape can be skipped and an older short one still fit. A verified row can count toward accuracy but be absent from Fact for variants. Narrow the sample and the loss can return without a new download. Compare fit rows with rows retaining tapes. When counting accuracy by completed verdicts, a later failure to extend the tail should not erase an existing verdict or turn an untested side into a miss.

### What the exit needs from before the fill

A long has a fixed take at 101. The first print after it reaches the book is 102. With a prevailing 100.20 on arrival the model treats the take as resting and fills at 101. With a prevailing 102 the take is already marketable and can fill at the first print of 102. These are replay decisions. An actual fill requires [execution evidence](reports.md#picture).

Before the entry fills, a valid print replaces the previous price for this line. Keep the latest one including ties at the fill and process the interval while the take travels. A stop based on an average can need earlier prints too. Test both consumers before shortening a tape.

**Same prices, different fast stop.** Buy at 100 with the original stop at 97. Test 99 instead. Two 10 ms dips to 98 are too brief for the duration rule but two consecutive volume-weighted readings below 99 can trigger. At 380 ms let the averaging window contain a nine-coin print at 100 and a one-coin dip at 98. At 460 ms let it contain two nine-coin prints at 100 and another one-coin dip. The readings are 99.80 and about 99.895. The 102 take can still fill. Reverse the quantities and 98.20 and 98.36 can trigger the stop.

Check the original verification and the packed variant input separately. A price-and-side encoding that returns zero quantity uses the last 98 for both averages and can fire at 460 ms even on the small dips. With 100 ms latency and the next eligible sell print at 600 ms priced at 100, ten coins would lose 20 of modelled gross proceeds relative to the 102 take. The original 97 still verifies. The quantity-preserving encoding must carry the same data to the column, search, single picture and volume formulas. At 12 bytes per print, 144 million bytes hold 12 million packed prints. Fractional milliseconds and overlong spans can still need 24-byte records, so the admitted sample can change. Reuse formula series within one search by row and both window bounds. Dropping a search should release its inputs. A run without formulas needs no per-print cache work.

## Where a gap matters

The take was placed at second 6, the original −2% stop first watches at 36, data are missing from 20 to 30 and the take fills at 60. A deeper −3% stop with the same timing and trigger is still off throughout the gap. Enable it at 16 and the price could have crossed it and recovered unseen. The actual stop tells us nothing about that interval. Keep moving exits out of this comparison, then add one back.

Crossing the gap depends on what could have acted. A price-following rule, pending move or deferred adjustment can invalidate a comparison. An active stop farther away but faster can still fire first. TapeGap can combine several holes between covered trade endpoints into one uncertain interval, from the end of the first span to the start of the last. Even with no later print, `InGap` can be the answer. `OpenAtWindowEnd` means the simulation did not close by the horizon. Neither supplies a realised sale. Bulk search can reject a gapped deal before this individual walk.

* SellLevel needs a nonzero delay, positive lookback and positive move count. A negative delay can use the model's minimum step. With zero delay the local lookback preparation can be skipped, but EMA formulas may still need the same source bars. A long needs the high, a short the low. Suppose the known part of the last hour has a high of 120. A bar straddling its start with high 110 cannot raise that maximum. At 130 the side of the boundary that set it matters.
* Verification judges a history shortfall only through the earlier of archived fill and reported close, or close without that fill. A variant open at a later adjustment can become unjudgeable. SellLevel and PumpMove ask for extremes through the due time among prints already seen. A later tick can advance the clock without belonging to that window. Check equal timestamps at both edges, a reversed interval and invalid prices.
* With `MarketAfterLatency` a resting take can fill after the trigger but before the stop order would arrive. Without a suitable later print the model can fall back to an earlier one after entry. If the search crosses the gap it can clear even the trigger timestamp. Scoring must distinguish no entry, an entered trade with an unknown exit, a trade known to remain open and a realised outcome.

**What is the open position worth?** On a whole tape, buy ten at 100, sell four at 101 and mark the remaining six at 97. The displayed column separates open trades. The search can use (4 × 101 + 6 × 97) / 10 = 98.6, or −14 before costs on a linear market. It includes costs on both sides. Excluding the remainder could reward simply waiting out a loss. This estimate records no sale of six at 97. An unjudgeable gap cannot be valued this way.

## Which market reaches the backtest?

### Three different boundaries

1. Scanned. A long download may find nothing passing the selection. Recording the scanned interval lets it resume without selecting any tape.
2. Selected. Physical recording precedes the transaction committing progress and collection membership. An interruption can leave stored data without that membership. Collection coordinates alone cannot prove the data are still there.
3. Protected. Union visible stretches per venue and market with ten minutes of warm-up before each. An unreadable collection database cannot establish that nothing claims the tape. With overlapping A and B, hide A. Its coordinates can remain while its download pauses and only B protects history. Hide B and neither protects it. Restore A and protection returns, but the paused download and any data already removed require separate checks.

Expanding a coin exposes stretches. Checking them changes the run. A period filter tests overlap. Today can admit an entire 23:55–00:10 stretch including a pre-midnight entry. An explicit cut at 00:02–00:05 sets a trading interval. Earlier inputs can warm the model and the run stops at 00:05. Ten minutes of storage protection do not set trading hours. Reapplying a selection rule to new data can produce different stretches from reopening stored coordinates.

### What did the model know then?

Each task combines a variant, venue, instrument and interval. Its own lists can exclude that market. Market prints alone cannot supply a Telegram or news signal. A reverse check of one actual trade needs one continuous span from entry to exit. Two covered edges that suffice for a picture can fail this test.

Check the tick step and quantity units. Core and saved-file inputs supply coins here. Venue data may count contracts. Linear conversion multiplies by coins per contract. Inverse conversion uses dollar face value divided by each print's price. Older station data can need inference from the values. Matching traded volume cannot establish that another order could have filled at that price.

Short candle history can shorten delta windows. Inspect BTC, venue and ticker inputs independently. A core can identify an exchange before its BTC market appears. A later lookup for BTC warm-up can therefore succeed after an earlier one for tick values. If sharing a catalogue scan, preserve the point at which the consumer needs its answer.

* **Venue delta.** ETH starts at noon. At 12:03 everything passes except possibly `Delta_Market_Max` of +2%. The first venue observation comes from another coin at 12:08 and is +4%. The input builder extends the first value back to the start, then holds each later observation from its own time. The 12:03 signal fails. Add an older report point of +1% at 12:01 and it passes with identical ETH trades. An individual replay can carry its one recorded delta throughout. A match does not prove the observation was available in real time.
* **BTC path.** A rising or flat candle supplies synthetic open, low, high, close. A falling candle supplies open, high, low, close. One available minute can suppress the five-minute bar for that whole interval. An extreme in another missing minute can disappear. No OHLC record establishes which extreme really came first.
* **Costs and capital.** The run can use reported latency, estimates from the core's own MoonShot movements or model delays. Whole-tape runs use leverage one and a large starting balance. Percentage scoring can still estimate notional relative to recorded spend. For ten bought at 100 and sold at 101, net 9 implies a cost of 1. Holding that entry and cost fixed, 102 gives 19. Whole-tape terms draw on multiple own trades and can use venue defaults elsewhere. These runs cannot establish that the live account could fund every entry.

Trust checks use actual trades of the strategy with entry-time settings. A close repeat can allow 1.5 seconds on entry, 2 seconds on exit and 0.3 percentage points of directional price movement from each entry. Long 100 → 101 and 110 → 111.1 both give 1%. Equal prices, exchange queue position and individual fills are outside this test. New model entries have no corresponding execution to check.

## Sample

### Training and holdout

Ten valued trades of one strategy close at exactly the same time. At 30% the [what-if report](channels.md#agent-requests) can reserve three. Batch coin picking separates core and strategy, excludes funding and unvalued trades and keeps equal close times together. Without a time boundary it can reserve zero. In deal replay remove training intervals that extend into the first validation read. Include the tail where a later alternative exit could happen. Whole tapes compare trading intervals, allowing warm-up to overlap.

Check the clock used for ordering. A at UTC+3 closes from 10:00 to 10:19 UTC. B at UTC closes from 11:00 to 11:19. Both groups qualify. When coin and threshold selection compare raw close values, B's 11 precedes A's 13. A pooled half split can train on the later group. Time selection orders by UTC close but tests schedule minutes on the core's own clock. Repeat with both on UTC. The display zone alone cannot repair the ordering. With 20 rows per core the pooled run can meet a 20-trade holdout minimum, while the same half split in a per-strategy batch leaves only ten each.

A reported MoonShot sample contains only spikes that reached its entries. Moving closer to market could add weaker spikes absent from the sample. With the corridor restriction enabled, keep the near edge fixed and modifiers off. Training rows allowed a far edge of 2%, today's strategy uses 3% and the candidate uses 2.5%. A single retained holdout row at 3% can disqualify the candidate **before** scoring its training profit. The guard sees all retained rows. Check profit on the training subset only. Whole-tape search disables it because new entries can be modelled there.

### A result with zero tapes complete

One tape, strategies A and B, current and V1. Both A replies and only current B have arrived. Column figures include A on both sides while zero tapes have all replies. Without proposed changes only current is needed. A refusal for B's V1 completes the replies, leaving current B available. A successful empty run means no entry. An exclusion by list has its own mark. Any current entry suffices for a tape with entries. Refusals on either side count once per completed tape.

When producing intermediate totals from borrowed answers, preserve the order each reader needs. Closed trades sorted stably by exit time determine drawdown. Ties can change it. The first refusal follows job order, with current taking priority. Shared remarks require more than one successful listed current run and an occurrence count matching that group. The worst result is one trade. Removing the best market subtracts all its closed results on that venue. With just one market that measure is absent. A stopped partial result belongs to its own generation. A partial summary can wait for a batch boundary after 250 ms. Completion needs a final summary even if it arrives sooner.

A comparison row can contain an actual trade and two simulated trades for the same strategy. Preserve the record key for the actual trade, and side, tape start and trade index for a simulation. Reordering the virtual list must not retarget a click by stale index. A click on the number chooses that trade. A click on the row can retain the previous column. When rebuilding, retain the selection or a visible neighbour from the old row. Switching to the real trade must retire simulated lines.

### Which strategies disappeared?

Numeric conditions use displayed precision. Raw 1.234 displayed as 1.23 can pass equality to 1.23. A dash differs from measured zero. Profit and average order can use different units. Percentage profit can coexist with averages in USDC and USDT. Clear only numeric conditions when checking the denominator, retaining Auto and readiness filters. A background pass has to reach rows still lacking its own result.

The threshold search has another missing-value rule. Equal edges take the last eligible bin. Below the minimum is a separate state. A missing detect measurement can go to the top bin so it survives a minimum-only test. Keep that convention separate from a missing numeric schema default, which resolves to zero even for UInt64. A malformed number supplies no default.

For a batch of 450 with 120 matching the current view, progress can reach 450/450 while findings describe 120. Count selected strategies by available keys, excluding a hidden core. Distinguish loading without a snapshot, an empty answer and a nonempty answer filtered to zero. Collapsing the table can save layout but must preserve station replies, earlier downloads and open settings. Recheck tail age, refusal changes and sorting on return. A late histogram must match its request. A coin search with no hits does not shorten the working blacklist used to explain coins without trades. Missing coverage and known zero coverage also need different counts.

For search cost, distinguish a point, an entry calculation and exit trials sharing the entry. Identical grids can give different estimates after another row matures or a new throughput measurement arrives. A known grid can still have no eligible starts. Sharing the button's sample and throughput with its tooltip can keep the point count visible without inventing a duration. A later confirmation can need a new estimate. A completed restart and a cancelled partial pass give different evidence. When advanced search becomes available at eight logical processors, the budget can still be six workers, five for search and one for the column. Check field selection, depth and restart limits at that boundary.

Two ways to save work have different preconditions. With no nonblank variant edits, skip building a field set. With edits but an empty grid, keep them until the grid can identify unknown fields. A disabled search probe can skip scanning for fit rows. When enabled, checking whether it should fire starts its delay and can consume its single run. Wait until loading completes and a suitable row exists.

Keep a completed pick for the same question separate from refreshed actuals. Compare incoming trades with the whole starting sample before holdout. Within the same period day, the stale-sample warning requires at least five additional trades and at least 5% growth. Five on 100 qualifies, five on 200 does not. Crossing midnight under Today can change the question without a new trade. Moving a range handle and releasing it can change the period. Clicking it without movement should preserve the result. Leaving the coin axis can stop outstanding work while preserving a completed selection. A late reply must not stop the replacement batch.

A requested report snapshot can keep its captured rows, period, core information and model when the page changes, but delivery still belongs to the requesting window. A saved file can outlive that window. Compare a cancelled picker with a failed one before treating absence as the user's choice.

## Apply

Stopping a search can preserve the best point found. Cancelling discards it. V1 remains an editable proposal. Where a strategy change preserves V1, distinguish the last search on A from the current destination B. A later manual edit also means the last search label cannot certify every field.

### The last permitted minute

A profitable order was placed at 12:15:30 and a losing one at 12:40:30. Time selection can isolate minute 15. It uses the placement minute on the core clock when usable, falling back to purchase then close. A calendar grouped by close cannot verify this schedule. The tuner includes both endpoint minutes. The live rule compares fractional times with strict bounds and treats equal endpoints as wrapping.

| WorkingTime field | Inclusive minute interpretation | Effect of sending those literal endpoints |
|---|---|---|
| `15-15` | Only minute 15 | Both example orders can pass because almost the whole hour is inside the wrapping test |
| `15-20` | Through minute 20 | 12:19:30 passes, 12:20:30 fails |

When encoding the end after the last selected minute, minute 15 becomes `15-16`, minute 59 becomes `59-0`. Sunday through 23:58 ends at `7.23:59` and through 23:59 at `7`. An existing saved equal-endpoint string does not reveal its author's intention. Compare a fractional minute with the exact boundary. A working MoonShot can have the time condition checked again while waiting on the exchange.

A group schedule can clear both IgnoreTime and IgnoreFilters. Blank fields are skipped. Writing hours alone can leave a prior weekday restriction in force and reactivate funding restrictions. Inspect the resulting schedule on each target, including untouched fields.

### Which change reaches each target?

**Can read A and B, can write only A.** Auto Overview can analyse A in the active group together with B outside it. Read scope and action scope differ. Filtering by action scope alone could silently keep just A. In Classic a legacy ID without a core could instead expand to every matching core. All selected targets must have a core and pass the write check before anything goes out. B blocks that joint write. This differs from two authorised sends with only one successful reply.

* Filter slots can hold five minutes in Delta3 on A and Delta2 on B. Writing slot 2 blindly can overwrite a different interval. Check overwritten or dropped filters with both slots occupied. Clearing IgnoreDelta can activate a dormant fifteen-minute rule. For integer bounds around 87.4, compare scoring 87 below and 88 above with what is actually saved. Preserve a fractional field such as 0.00567 and an explicit zero that disables a bound. A number's place inside a formula is meaningful only in the same formula.
* Coin suggestions score a particular list. BTC lost 50, ETH earned 10 and the rest earned 10. Excluding BTC and ETH gives +10 instead of −30. Remove BTC from the suggestion and apply only the ETH exclusion. The same sample now gives −40. Recompute the remaining proposal. A removed token can remain visible for Undo while Copy uses the active list. Verify BTC and BTC_0626 separately. Removing an explicit BTC token cannot cancel a remaining `BT*` mask.
* A shared editor shows the union. A allows only BTC and B only ETH. Remove BTC and ETH remains visible. Subtracting per target leaves B unchanged but clears A's whitelist. On a full core A can now admit BTC or SOL subject to other filters. If A originally allowed both, it retains ETH. An empty whitelist removes the restriction, whereas a nonempty one matching nothing in the sample gives zero trades. Show every newly unrestricted target at confirmation.
* Trace **when** the lists become final. A bulk write prepared from the replica before confirmation can lose an intervening addition of SOL even if it rechecks targets. Recomputing the lists needs the actual core and ID, its own schema and strategy row, pending changes and queued menu edits at confirmation. If A lost ETH while the dialog was open, subtracting BTC can now lift a restriction the trader never confirmed. Stop that preparation and show the changed scope. A reread cannot include a remote change that has not arrived.

A historical row suffices for study. It cannot authorise a write. Recheck workspace, dialog, live targets, formula and types before sending. An unavailable destination or invalid value can prevent preparation for everyone. Once sent, [confirmation](strategies.md#apply) is per core. A late failure on A survives success on B. A copied strategy gets a different ID and starts unchecked. This path does not request an update to working entries. Check accepted fields, participating strategies and the **next eligible order**. An old position can retain its earlier stop.
