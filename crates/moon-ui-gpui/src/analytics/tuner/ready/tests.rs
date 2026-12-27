//! Synthetic regressions for the strategy list's readiness pass: batching, ordering, cancel,
//! the rerun gap. No user data, no live view.
// Not `super::*`: the parent's `gpui::*` brings gpui's own `test` attribute.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::super::ticks::readiness::Readiness;
use super::super::ticks::signature::SamplePolicy;
use super::super::ticks::state::DealRow;
use super::super::ticks::state::{RowAddress, TapeStatus, TicksData};
use super::super::ticks::{Fetched, PackedTape};
use super::{
    ChunkLimits, LAUNCH_DEBOUNCE, RERUN_GAP, ReadyClass, ReadyFilter, ReadyKey, ReadyPass,
    ReadyProgress, ReadyRun, count_strategies, group_by_strategy, verdict_deadline,
};
use crate::analytics::bg::{LatestReads, ReadLane};
use crate::analytics::cache::{CacheKey, CacheRevisions};
use moon_core::db::analytics::Query;
use moon_core::db::tuner::ticks::{Deal, Deltas, ModelSettings};

mod real_data;

impl ReadyPass {
    fn begin(&mut self, key: ReadyKey, now: Instant) -> (u64, Arc<ReadyProgress>) {
        self.start(key, now, None)
    }
}

/// Removing the warm-up or completion guards would show unstable or finished-pass estimates.
#[test]
fn eta_waits_for_work_and_warmup_and_stops_at_completion() {
    assert_eq!(super::eta(0, 10, Duration::from_secs(10)), None);
    assert_eq!(super::eta(1, 10, Duration::from_millis(2999)), None);
    assert_eq!(super::eta(10, 10, Duration::from_secs(10)), None);
    assert_eq!(super::eta(11, 10, Duration::from_secs(10)), None);
    assert_eq!(
        super::eta(2, 8, Duration::from_secs(3)),
        Some(Duration::from_secs(9))
    );
    assert_eq!(
        super::eta(2, 14, Duration::from_secs(3)),
        Some(Duration::from_secs(18))
    );
}

/// A filtered list of 120 rows still reports one complete background batch.
#[test]
fn readiness_progress_uses_the_running_batch_even_with_a_short_list() {
    let _locale = crate::test_locale::force("en");
    let mut pass = ReadyPass::default();
    let (_, progress) = pass.begin(key(1, 1), Instant::now());
    progress.total.store(450, Ordering::Relaxed);
    progress.done.store(450, Ordering::Relaxed);
    assert_eq!(
        pass.status(30, 120).unwrap().0,
        rust_i18n::t!("analytics.ready.progress", k = 450, m = 450).to_string()
    );
}

/// Kept strategies must not inflate measured speed during a partial readiness pass.
#[test]
fn partial_eta_excludes_kept_strategies() {
    let progress = ReadyProgress::default();
    progress.done.store(2, Ordering::Relaxed);
    progress.total.store(8, Ordering::Relaxed);
    progress.kept.store(100, Ordering::Relaxed);
    assert_eq!(progress.counts(), (102, 108));
    assert_eq!(
        progress.remaining(Duration::from_secs(6)),
        Some(Duration::from_secs(18))
    );
}

fn deal(uid: i64, strategy_id: i64, core_uid: u64) -> Deal {
    Deal {
        report_uid: uid,
        record_id: 0,
        core_uid,
        core_name: String::new(),
        strategy_id,
        kind: "Spread".into(),
        coin: "XALPHA".into(),
        buy_ms: 1_000,
        close_ms: 2_000,
        buy_price: 1.0,
        sell_price: 1.01,
        spent: 100.0,
        is_short: false,
        sell_reason: String::new(),
        fact_pnl: 0.0,
        sizing: None,
        pnl_pct: false,
        profit: None,
        deltas: Deltas::default(),
        tick: None,
        pre_spike_ask: None,
        archived_take: None,
        fact_modifier: None,
        hook_depth_pct: None,
        drops_detect: None,
        hook_stated_take_pct: None,
        strike_detect: None,
        step_lag_ms: 0.0,
        ticker_phase: None,
        round_trip_ms: None,
        leverage: None,
        stop_anchor: None,
        delta_track: None,
        quotes: None,
        bars: None,
        own_entry: None,
        buy_set_ms: None,
        corridor: None,
        entry_placed: None,
        gap: None,
    }
}

fn key(scope_gen: u64, report_gen: u64) -> ReadyKey {
    // Class and status lines translate; the first lookup must not run on the 2 MiB test stack.
    crate::test_locale::warm();
    ReadyKey {
        scope_gen,
        report_gen,
        tape_rev: 0,
        model: ModelSettings::default(),
        sample: SamplePolicy {
            min_tail_s: 30,
            margin_ms: 0,
            long_position_ms: 0,
            entry_tape: crate::analytics::tuner::ticks::entry_tape::ALL,
        },
        refusal_revision: 0,
        addresses_rev: 0,
        calibration_rev: 0,
        selection: 0,
    }
}

fn ready(fit: usize, covered: usize) -> Readiness {
    Readiness {
        fit,
        covered,
        fetchable: 0,
        ..Readiness::default()
    }
}

/// Even a no-tape refusal names the search floor and omits a zero-yield fetch suggestion.
#[test]
fn readiness_tooltips_show_the_floor_breakdown_and_only_positive_fetch_yield() {
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        let counts = Readiness {
            deals: 31,
            no_tape: 7,
            short_tail: 2,
            holed: 1,
            missed: 3,
            unjudged: 4,
            fit: 14,
            covered: 24,
            fetchable: 0,
        };
        let text = super::cell_tip(&counts);
        assert!(text.contains(&Readiness::min().to_string()));
        assert!(text.contains("31") && text.contains("14"));
        let key = super::super::plural_key("analytics.ticks.why.fetchable", 0);
        let fetch_line = rust_i18n::t!(key.as_str(), n = 0).to_string();
        assert!(!text.contains(&fetch_line));
        let counts = Readiness {
            fetchable: 9,
            ..counts
        };
        for n in [1, 2, 9, 21] {
            let key = super::super::plural_key("analytics.ticks.why.fetchable", n);
            assert!(
                super::cell_tip(&Readiness {
                    fetchable: n,
                    ..counts
                })
                .contains(&rust_i18n::t!(key.as_str(), n = n).to_string())
            );
        }
        let text = super::cell_tip(&Readiness::default());
        assert!(text.contains(&Readiness::min().to_string()));
        assert!(!text.contains("analytics."));
    }
}

/// Many strategies counted between two ticks fold in ONE batch: one generation bump, one
/// repaint — never one per strategy.
#[test]
fn partial_counts_fold_once_per_tick() {
    let mut pass = ReadyPass::default();
    let (seq, progress) = pass.begin(key(1, 1), Instant::now());
    let before = pass.generation;
    for i in 0..50 {
        progress.push(format!("{i}@1"), ready(i, i));
    }
    assert!(pass.absorb(seq));
    assert_eq!(pass.generation, before + 1, "one bump for the whole batch");
    assert_eq!(pass.counts.len(), 50);
    assert!(
        !pass.absorb(seq),
        "an empty tick folds nothing and repaints nothing"
    );
    assert_eq!(pass.generation, before + 1);
    progress.push("x@1".into(), ready(1, 1));
    assert!(
        !pass.absorb(seq + 1),
        "a superseded pass's counts are not folded"
    );
}

/// A report move keeps the old counts on screen until the new pass replaces them; a scope move
/// drops them, they describe nothing any more.
#[test]
fn a_report_move_keeps_the_counts_a_scope_move_drops_them() {
    let mut pass = ReadyPass::default();
    let (seq, _) = pass.begin(key(1, 1), Instant::now());
    let counts = HashMap::from([("1@1".to_string(), ready(30, 30))]);
    assert_eq!(pass.land(seq, Ok(Some(counts))), (true, false));
    assert!(matches!(pass.run, ReadyRun::Done));
    assert_eq!(
        pass.class("7@7"),
        ReadyClass::NoTape,
        "a strategy without trades is answered once the pass is done, not left on the dash"
    );
    pass.begin(key(1, 2), Instant::now());
    assert_eq!(pass.counts.len(), 1);
    pass.begin(key(2, 2), Instant::now());
    assert!(pass.counts.is_empty());
}

/// A report or tape change waits out the rerun gap since the last start; a first pass and a
/// scope change only wait the debounce.
#[test]
fn reruns_for_a_report_change_wait_the_gap() {
    let mut pass = ReadyPass::default();
    let now = Instant::now();
    assert_eq!(pass.delay(&key(1, 1), now), LAUNCH_DEBOUNCE);
    pass.begin(key(1, 1), now);
    assert_eq!(pass.delay(&key(1, 2), now), RERUN_GAP);
    assert_eq!(pass.delay(&key(2, 2), now), LAUNCH_DEBOUNCE);
    assert_eq!(
        pass.delay(&key(1, 2), now + RERUN_GAP + Duration::from_secs(1)),
        LAUNCH_DEBOUNCE
    );
}

/// The filter only narrows on "Entry/Exit"; a strategy without a count is pending until the
/// pass fails, then unread.
#[test]
fn the_filter_is_off_elsewhere_and_missing_rows_are_pending() {
    let mut pass = ReadyPass {
        chosen: Some(ReadyFilter::Can),
        ..Default::default()
    };
    assert_eq!(pass.filter(true), ReadyFilter::Can);
    assert_eq!(pass.filter(false), ReadyFilter::All);
    assert_eq!(pass.class("9@9"), ReadyClass::Pending);
    let (seq, _) = pass.begin(key(1, 1), Instant::now());
    pass.land(seq, Err(moon_core::db::ReadFail::NotReady));
    assert_eq!(pass.class("9@9"), ReadyClass::Unread);
    assert!(ReadyFilter::Can.keeps(ReadyClass::Can { fit: 30 }));
    assert!(!ReadyFilter::Can.keeps(ReadyClass::Few { fit: 3 }));
    assert!(!ReadyFilter::Can.keeps(ReadyClass::Pending));
}

/// The rows on screen are counted first, in the list's order; a strategy without an address
/// counts without being replayed; a cancel stops the pass.
#[test]
fn strategies_are_counted_in_list_order_and_a_cancel_stops() {
    let deals = vec![deal(1, 1, 1), deal(2, 2, 1), deal(3, 3, 1), deal(4, 2, 1)];
    let groups = group_by_strategy(deals, &HashMap::new(), &["3@1".into(), "1@1".into()]);
    let order: Vec<&str> = groups.iter().map(|g| g.0.as_str()).collect();
    assert_eq!(order, ["3@1", "1@1", "2@1"]);
    assert_eq!(groups[2].1.len(), 2);
    let progress = ReadyProgress::default();
    let replays = AtomicUsize::new(0);
    let out = count_strategies(
        groups.clone(),
        |_| {
            replays.fetch_add(1, Ordering::Relaxed);
            empty_fetch()
        },
        |_| Vec::<DealRow>::new(),
        &progress,
        limits(64),
        0,
        0,
    )
    .expect("not cancelled");
    assert_eq!(
        replays.load(Ordering::Relaxed),
        0,
        "no address, nothing to fetch"
    );
    assert_eq!(out.len(), 3);
    assert_eq!(out["2@1"].covered, 0);
    assert_eq!(progress.counts(), (3, 3));
    assert_eq!(progress.drain().len(), 3);
    let cancelled = ReadyProgress::default();
    cancelled.cancel();
    assert!(
        count_strategies(
            groups,
            |_| empty_fetch(),
            |_| Vec::new(),
            &cancelled,
            limits(64),
            0,
            0
        )
        .is_none()
    );
}

fn market(coin: &str) -> (String, String) {
    ("EXA".to_string(), coin.to_string())
}

/// A finished pass: "1@1" has a tapeless row on XALPHA, "2@1" is fully covered.
fn finished() -> ReadyPass {
    let mut pass = ReadyPass::default();
    let (seq, progress) = pass.begin(key(1, 1), Instant::now());
    progress.wait_on("1@1", market("XALPHA"));
    let counts = HashMap::from([
        ("1@1".to_string(), ready(3, 3)),
        ("2@1".to_string(), ready(40, 40)),
    ]);
    assert_eq!(pass.land(seq, Ok(Some(counts))), (true, false));
    pass
}

/// Leaving the tab and coming back, or picking a row, moves the tape revision (the card's own
/// replay files its markets) and nothing else: the finished counts stand, no pass starts and
/// the finished caption stays.
#[test]
fn a_tape_move_that_touches_no_tapeless_row_keeps_the_finished_pass() {
    let mut pass = finished();
    let seq = pass.seq;
    let moved = ReadyKey {
        tape_rev: 7,
        ..key(1, 1)
    };
    let refiled = HashSet::from([market("XBETA")]);
    let stale = pass
        .stale_strategies(&moved, &refiled, 0)
        .expect("same scope");
    assert!(stale.is_empty());
    pass.adopt(moved);
    assert_eq!(pass.launched, Some(moved));
    assert_eq!(pass.seq, seq, "no new pass");
    assert!(matches!(pass.run, ReadyRun::Done));
    assert_eq!(pass.counts.len(), 2);
    assert_eq!(
        pass.status(1, 2),
        Some((
            rust_i18n::t!("analytics.ready.done", n = 1, m = 2).to_string(),
            false
        ))
    );
    assert_eq!(
        pass.stale_strategies(&moved, &HashSet::new(), 0),
        Some(HashSet::new()),
        "the same inputs again ask for nothing"
    );
}

/// A covered strategy is not recounted for its market's filing: only a tapeless row can gain.
#[test]
fn a_filing_recounts_only_the_strategies_waiting_on_it() {
    let mut pass = finished();
    let moved = ReadyKey {
        tape_rev: 7,
        ..key(1, 1)
    };
    let refiled = HashSet::from([market("XALPHA")]);
    let stale = pass
        .stale_strategies(&moved, &refiled, 0)
        .expect("same scope");
    assert_eq!(stale, HashSet::from(["1@1".to_string()]));
    let (seq, progress) = pass.start(moved, Instant::now(), Some(&stale));
    assert_eq!(pass.counts.len(), 2, "the kept counts stay on screen");
    assert_eq!(
        progress.counts(),
        (1, 2),
        "the kept strategy counts as done, the stale one is still owed"
    );
    assert!(
        pass.fraction().is_some_and(|f| f < 1.0),
        "the bar is not full yet"
    );
    let counts = HashMap::from([("1@1".to_string(), ready(30, 30))]);
    assert_eq!(pass.land(seq, Ok(Some(counts))), (true, false));
    assert_eq!(pass.counts.len(), 2, "merged, not replaced");
    assert_eq!(pass.counts["1@1"].fit, 30);
    assert_eq!(pass.counts["2@1"].fit, 40);
    assert_eq!(
        pass.stale_strategies(&moved, &refiled, 0),
        Some(HashSet::new()),
        "the recount left nothing waiting on XALPHA"
    );
}

/// A station refusal change is per market: it never restarts the pass, and only the strategy
/// with a tapeless row on the market whose refusals changed is recounted — the other keeps its
/// count and class on screen through the recount.
#[test]
fn a_refusal_change_recounts_only_the_strategies_on_its_market() {
    let mut pass = finished();
    let moved = ReadyKey {
        refusal_revision: 3,
        ..key(1, 1)
    };
    assert!(
        !key(1, 1).restarts(&moved),
        "a refusal change is no restart"
    );
    let mut stale = pass
        .stale_strategies(&moved, &HashSet::new(), 0)
        .expect("a refusal change is a partial recount");
    assert!(stale.is_empty());
    assert!(
        pass.trading_on(&HashSet::from([market("XBETA")]))
            .is_empty(),
        "another market"
    );
    stale.extend(pass.trading_on(&HashSet::from([market("XALPHA")])));
    assert_eq!(stale, HashSet::from(["1@1".to_string()]));
    let (seq, _) = pass.start(moved, Instant::now(), Some(&stale));
    assert_eq!(pass.counts.len(), 2, "no clear");
    assert_eq!(pass.class("2@1"), ReadyClass::of(&ready(40, 40)));
    assert_eq!(
        pass.class("1@1"),
        ReadyClass::of(&ready(3, 3)),
        "old class until recounted"
    );
    let counts = HashMap::from([("1@1".to_string(), ready(30, 30))]);
    assert_eq!(pass.land(seq, Ok(Some(counts))), (true, false));
    assert_eq!(pass.counts["1@1"].fit, 30);
    assert_eq!(pass.counts["2@1"].fit, 40, "kept");
}

/// A covered row's short tail is admitted or not by the station's refusals, so a refusal change
/// on its market recounts it, while a filing there leaves it standing.
#[test]
fn a_refusal_change_recounts_a_covered_strategy_on_its_market() {
    let mut pass = ReadyPass::default();
    let (seq, progress) = pass.begin(key(1, 1), Instant::now());
    progress.trades_on("2@1", market("XGAMMA"));
    let counts = HashMap::from([("2@1".to_string(), ready(40, 40))]);
    assert_eq!(pass.land(seq, Ok(Some(counts))), (true, false));
    let gamma = HashSet::from([market("XGAMMA")]);
    assert_eq!(
        pass.stale_strategies(&key(1, 1), &gamma, 0),
        Some(HashSet::new()),
        "a filing cannot change a covered row"
    );
    assert_eq!(pass.trading_on(&gamma), HashSet::from(["2@1".to_string()]));
}

/// A scope, model or sample move asks for a whole pass; so does anything before one finished.
#[test]
fn a_real_input_change_recounts_everything() {
    let pass = finished();
    let none = HashSet::new();
    let report = pass.stale_strategies(&key(1, 2), &none, 0);
    assert_eq!(
        report,
        Some(HashSet::new()),
        "a report move reads before it decides"
    );
    assert!(!pass.stands(&key(1, 2), report.as_ref()), "report moved");
    let window = ReadyKey {
        sample: SamplePolicy {
            margin_ms: 180_000,
            ..key(1, 1).sample
        },
        ..key(1, 1)
    };
    assert_eq!(
        pass.stale_strategies(&window, &none, 0),
        None,
        "window moved"
    );
    assert_eq!(
        pass.stale_strategies(&key(2, 1), &none, 0),
        None,
        "scope moved"
    );
    let model = ReadyKey {
        sample: SamplePolicy {
            min_tail_s: 60,
            ..key(1, 1).sample
        },
        ..key(1, 1)
    };
    assert_eq!(pass.stale_strategies(&model, &none, 0), None, "model moved");
    let mut running = ReadyPass::default();
    assert_eq!(
        running.stale_strategies(&key(1, 1), &none, 0),
        None,
        "never ran"
    );
    running.begin(key(1, 1), Instant::now());
    assert_eq!(
        running.stale_strategies(&key(1, 1), &none, 0),
        None,
        "still running"
    );
}

fn limits(max_count: usize) -> ChunkLimits {
    ChunkLimits {
        first_count: max_count,
        max_count,
        max_bytes: usize::MAX,
    }
}

fn empty_fetch() -> Fetched {
    Fetched {
        rows: Vec::new(),
        tapes: HashMap::new(),
        traces: HashMap::new(),
        settled: Default::default(),
    }
}

fn address() -> Arc<RowAddress> {
    Arc::new(RowAddress {
        core_uid: 1,
        venue: Some(moon_core::venue::Venue {
            brand: moon_core::venue::Brand::Bybit,
            kind: moon_core::venue::MarketKind::Futures,
        }),
        exchange_key: "2:00000000".into(),
        market: "XALPHAUSDT".into(),
        btc_market: None,
        tick_value: moon_core::market::trade_replay::venue_caps::TickValue::Base,
    })
}

/// Losing an unlisted address must not turn resolved rows into the pipeline's unaddressed set.
#[test]
fn unlisted_readiness_fetches_and_replays_resolved_rows() {
    let mut address = address();
    Arc::make_mut(&mut address).venue = None;
    Arc::make_mut(&mut address).exchange_key = moon_core::fixture::unlisted::EXCHANGE_KEY.into();
    let groups = vec![("200@1".into(), vec![(deal(200, 200, 1), Some(address))])];
    let progress = ReadyProgress::default();
    let counts = count_strategies(
        groups,
        fake_fetch,
        fake_replay,
        &progress,
        ChunkLimits {
            first_count: 1,
            max_count: 1,
            max_bytes: usize::MAX,
        },
        0,
        0,
    )
    .expect("not cancelled");
    assert_eq!(counts["200@1"].covered, 1);
}

/// A covered row whose tail is short of the floor is not fully held: a filing on its market can
/// turn it fit, so its strategy waits on that market. One holding the floor does not. Filed as
/// covered, the short one's strategy stayed one fit deal behind the card after the station
/// extended its tail.
#[test]
fn a_covered_row_with_a_short_tail_waits_on_its_market() {
    let groups = vec![
        ("1@1".into(), vec![(deal(2, 1, 1), Some(address()))]),
        ("2@1".into(), vec![(deal(4, 2, 1), Some(address()))]),
    ];
    let progress = ReadyProgress::default();
    count_strategies(
        groups,
        fake_fetch,
        |fetched| {
            fake_replay(fetched)
                .into_iter()
                .map(|mut row| {
                    let trail = if row.deal.report_uid == 2 {
                        10_000
                    } else {
                        60_000
                    };
                    row.held = Some((0, trail));
                    row
                })
                .collect()
        },
        &progress,
        limits(64),
        0,
        30,
    )
    .expect("not cancelled");
    let mut waiting = progress.drain_waiting();
    waiting.sort();
    let market = ("2:00000000".to_string(), "XALPHAUSDT".to_string());
    assert_eq!(
        waiting,
        vec![
            ("1@1".to_string(), market.clone(), true),
            ("2@1".to_string(), market, false),
        ]
    );
}

/// A fake stage C read: the targets as rows, nothing asked of a worker.
fn fake_fetch(targets: Vec<(Deal, Arc<RowAddress>)>) -> Fetched {
    let settled = targets.iter().map(|(deal, _)| deal.key()).collect();
    Fetched {
        settled,
        rows: targets
            .into_iter()
            .map(|(deal, address)| DealRow {
                deal,
                tape: TapeStatus::Missing,
                verdict: None,
                address: Some(address),
                ticks: None,
                entry_line: None,
                held: None,
            })
            .collect(),
        tapes: HashMap::new(),
        traces: HashMap::new(),
    }
}

/// A fake replay that decides every row off its uid alone: every second row covered.
fn fake_replay(fetched: Fetched) -> Vec<DealRow> {
    fetched
        .rows
        .into_iter()
        .map(|mut row| {
            if row.deal.report_uid % 2 == 0 {
                row.tape = TapeStatus::Covered;
            }
            row
        })
        .collect()
}

/// Strategies of 1 to 6 deals, every third deal without an address.
fn many_groups() -> Vec<super::StrategyRows> {
    let mut uid = 0;
    (0..23)
        .map(|s| {
            let rows = (0..=(s % 6))
                .map(|_| {
                    uid += 1;
                    let address = (uid % 3 != 0).then(address);
                    (deal(uid, s, 1), address)
                })
                .collect();
            (format!("{s}@1"), rows)
        })
        .collect()
}

/// What each strategy counts to, one at a time, without the pipeline.
fn sequential(groups: &[super::StrategyRows]) -> HashMap<String, Readiness> {
    groups
        .iter()
        .map(|(key, rows)| {
            let targets: Vec<(Deal, Arc<RowAddress>)> = rows
                .iter()
                .filter_map(|(d, a)| Some((d.clone(), a.clone()?)))
                .collect();
            let mut replayed = if targets.is_empty() {
                Vec::new()
            } else {
                fake_replay(fake_fetch(targets))
            };
            replayed.extend(
                rows.iter()
                    .filter(|(_, a)| a.is_none())
                    .map(|(d, _)| DealRow {
                        deal: d.clone(),
                        tape: TapeStatus::NoAddress,
                        verdict: None,
                        address: None,
                        ticks: None,
                        entry_line: None,
                        held: None,
                    }),
            );
            let mut data = TicksData {
                rows: replayed.into(),
                ..Default::default()
            };
            data.retain_within_cap();
            (key.clone(), Readiness::of_rows(&data.rows, 0, 0))
        })
        .collect()
}

/// Chunks of one, of three and of everything count exactly what one strategy at a time
/// counts, and every strategy reaches the progress.
#[test]
fn the_pipeline_counts_what_a_sequential_pass_counts_at_any_chunk_size() {
    let groups = many_groups();
    let reference = sequential(&groups);
    for cap in [1, 3, 64] {
        let progress = ReadyProgress::default();
        let out = count_strategies(
            groups.clone(),
            fake_fetch,
            fake_replay,
            &progress,
            limits(cap),
            0,
            0,
        )
        .expect("not cancelled");
        assert_eq!(out, reference, "chunk cap {cap}");
        assert_eq!(progress.counts(), (groups.len(), groups.len()));
        assert_eq!(progress.drain().len(), groups.len());
    }
}

fn fit_verdict() -> moon_core::db::tuner::ticks::Verdict {
    use moon_core::db::tuner::ticks::verify;
    moon_core::db::tuner::ticks::Verdict {
        entry: Some(true),
        entry_dev_pct: None,
        exit: Some(true),
        exit_dev_pct: None,
        fill: None,
        exit_kind: None,
        line_points: None,
        entry_finding: verify::EntryFinding::Hit,
        exit_finding: verify::ExitFinding::Hit,
        fill_clock_ms: None,
        rules: verify::RuleFlags::default(),
        stop: verify::StopFacts::default(),
        ticker_phase: None,
    }
}

/// Two strategies whose tapes each fit the card's memory cap but not together: each is
/// counted under its own cap, so both keep their fit row.
#[test]
fn each_strategy_is_held_to_its_own_memory_cap() {
    let cap = super::super::ticks::state::MAX_RETAINED_BYTES;
    // Each tape uses 5/8 of the cap.
    let tape = PackedTape::Packed {
        base_ms: 0,
        prints: vec![(0, 1.0, 1.0); cap / 12 * 5 / 8].into(),
    };
    assert!(tape.bytes() < cap);
    assert!(2 * tape.bytes() > cap);
    let groups = vec![
        ("1@1".to_string(), vec![(deal(1, 1, 1), Some(address()))]),
        ("2@1".to_string(), vec![(deal(2, 2, 1), Some(address()))]),
    ];
    let replay = |fetched: Fetched| -> Vec<DealRow> {
        fetched
            .rows
            .into_iter()
            .map(|mut row| {
                row.tape = TapeStatus::Covered;
                row.verdict = Some(fit_verdict());
                row.ticks = Some(tape.clone());
                row.held = Some((0, 3_600_000));
                row
            })
            .collect()
    };
    let out = count_strategies(
        groups,
        fake_fetch,
        replay,
        &ReadyProgress::default(),
        limits(64),
        0,
        0,
    )
    .expect("not cancelled");
    assert_eq!(out["1@1"].fit, 1);
    assert_eq!(out["2@1"].fit, 1);
}

/// A cancel while the first chunk replays stops the pass: no counts, and the chunk after the
/// one already fetched ahead is never fetched.
#[test]
fn a_cancel_stops_before_the_next_chunk_is_fetched() {
    let groups: Vec<super::StrategyRows> = (0..5)
        .map(|s| (format!("{s}@1"), vec![(deal(s, s, 1), Some(address()))]))
        .collect();
    let progress = ReadyProgress::default();
    let fetched = std::sync::Mutex::new(Vec::new());
    let out = count_strategies(
        groups,
        |targets| {
            fetched.lock().unwrap().push(targets[0].0.strategy_id);
            fake_fetch(targets)
        },
        |rows| {
            progress.cancel();
            fake_replay(rows)
        },
        &progress,
        limits(1),
        0,
        0,
    );
    assert!(out.is_none());
    let fetched = fetched.into_inner().unwrap();
    assert!(
        !fetched.contains(&2),
        "the third chunk was fetched: {fetched:?}"
    );
}

/// The caller's read token reaches the fetch thread and every replay task, so the app's
/// abandoned pass stops wherever it is.
#[test]
fn the_read_token_reaches_the_fetch_thread_and_every_replay_task() {
    let groups = many_groups();
    // Every strategy of `many_groups` has an addressed deal.
    let addressed = groups.len();
    let seen_fetch = AtomicUsize::new(0);
    let seen_replay = AtomicUsize::new(0);
    let token = moon_core::db::ReadCancellation::new();
    let probe = token.clone();
    let ours =
        || moon_core::db::current_read_cancellation().is_some_and(|t| t.same_request(&probe));
    moon_core::db::with_read_cancellation(token, || {
        count_strategies(
            groups,
            |targets| {
                if ours() {
                    seen_fetch.fetch_add(1, Ordering::Relaxed);
                }
                fake_fetch(targets)
            },
            |rows| {
                if ours() {
                    seen_replay.fetch_add(1, Ordering::Relaxed);
                }
                fake_replay(rows)
            },
            &ReadyProgress::default(),
            limits(3),
            0,
            0,
        )
    })
    .expect("not cancelled");
    assert_eq!(seen_fetch.load(Ordering::Relaxed), addressed);
    assert_eq!(seen_replay.load(Ordering::Relaxed), addressed);
}

/// A pass whose tapes reach the budget stops reading until the replay frees room: in memory,
/// never more than the budget and the one strategy fetched when it was reached.
#[test]
fn the_fetch_waits_for_room_at_the_byte_budget() {
    let groups: Vec<super::StrategyRows> = (0..12)
        .map(|s| (format!("{s}@1"), vec![(deal(s, s, 1), Some(address()))]))
        .collect();
    let per_tick = std::mem::size_of::<moon_core::feed::types::Tick>();
    let fetch = |targets: Vec<(Deal, Arc<RowAddress>)>| {
        let mut fetched = fake_fetch(targets);
        let tick = moon_core::feed::types::Tick {
            time_ms: 0.0,
            price: 1.0,
            qty: 1.0,
            side: moon_core::feed::types::Side::Buy,
        };
        let deals: Vec<Deal> = fetched.rows.iter().map(|r| r.deal.clone()).collect();
        for deal in deals {
            let window =
                moon_core::db::tuner::ticks::model_window(&deal, 0, i64::MAX).expect("a window");
            fetched.tapes.insert(
                deal.key(),
                (
                    vec![tick; 10],
                    moon_core::market::trade_replay::Coverage::none(),
                    window,
                ),
            );
        }
        fetched
    };
    // A slow replay, so the fetch thread runs into the budget.
    let replay = |rows: Fetched| {
        std::thread::sleep(Duration::from_millis(5));
        fake_replay(rows)
    };
    let progress = ReadyProgress::default();
    let out = count_strategies(
        groups,
        fetch,
        replay,
        &progress,
        ChunkLimits {
            first_count: 64,
            max_count: 64,
            max_bytes: 30 * per_tick,
        },
        0,
        0,
    )
    .expect("not cancelled");
    assert_eq!(out.len(), 12);
    assert!(
        progress.peak_bytes() <= 40 * per_tick,
        "peak {} prints over the budget and one strategy",
        progress.peak_bytes() / per_tick
    );
    assert!(
        progress.chunks.lock().unwrap().len() >= 4,
        "the budget cut the chunks"
    );
}

/// The first chunk is small so the first counts land early; each next one doubles up to the
/// cap.
#[test]
fn chunks_start_small_and_double_up_to_the_cap() {
    let groups: Vec<super::StrategyRows> = (0..40)
        .map(|s| (format!("{s}@1"), vec![(deal(s, s, 1), Some(address()))]))
        .collect();
    let progress = ReadyProgress::default();
    count_strategies(
        groups,
        fake_fetch,
        fake_replay,
        &progress,
        ChunkLimits {
            first_count: 4,
            max_count: 12,
            max_bytes: usize::MAX,
        },
        0,
        0,
    )
    .expect("not cancelled");
    assert_eq!(*progress.chunks.lock().unwrap(), vec![4, 8, 12, 12, 4]);
}

/// A replay that panics while the fetch thread waits at the byte budget: the panic reaches the
/// caller in bounded time instead of leaving the fetch thread waiting for bytes nobody frees.
#[test]
fn a_panicking_replay_does_not_leave_the_fetch_waiting() {
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let groups: Vec<super::StrategyRows> = (0..4)
            .map(|s| (format!("{s}@1"), vec![(deal(s, s, 1), Some(address()))]))
            .collect();
        let per_tick = std::mem::size_of::<moon_core::feed::types::Tick>();
        let fetch = |targets: Vec<(Deal, Arc<RowAddress>)>| {
            let mut fetched = fake_fetch(targets);
            let tick = moon_core::feed::types::Tick {
                time_ms: 0.0,
                price: 1.0,
                qty: 1.0,
                side: moon_core::feed::types::Side::Buy,
            };
            let deals: Vec<Deal> = fetched.rows.iter().map(|r| r.deal.clone()).collect();
            for deal in deals {
                let window = moon_core::db::tuner::ticks::model_window(&deal, 0, i64::MAX)
                    .expect("a window");
                fetched.tapes.insert(
                    deal.key(),
                    (
                        vec![tick; 10],
                        moon_core::market::trade_replay::Coverage::none(),
                        window,
                    ),
                );
            }
            fetched
        };
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            count_strategies(
                groups,
                fetch,
                |_: Fetched| -> Vec<DealRow> { panic!("synthetic replay failure") },
                &ReadyProgress::default(),
                ChunkLimits {
                    first_count: 64,
                    max_count: 64,
                    // One strategy fills it: the fetch thread waits for room right away.
                    max_bytes: 10 * per_tick,
                },
                0,
                0,
            )
        }));
        let _ = done.send(outcome.is_err());
    });
    let panicked = finished
        .recv_timeout(Duration::from_secs(10))
        .expect("the pass hung after its replay panicked");
    assert!(panicked, "the replay's panic reaches the caller");
}

/// Reordering two records with no report uid must not trigger a replay. Reassigning their
/// tape addresses must, even when both sets of deals and addresses stay the same.
#[test]
fn readiness_pairs_tape_addresses_with_their_record_when_report_uids_are_absent() {
    let mut first = deal(0, 1, 1);
    first.record_id = 91;
    let mut second = first.clone();
    second.record_id = 92;
    second.coin = "XBETA".into();
    let alpha = address();
    let mut beta = address();
    Arc::make_mut(&mut beta).market = "XBETA".into();
    let mut rows = [(first, Some(alpha)), (second, Some(beta))];
    let signature = super::group_signature(&rows);
    rows.reverse();
    assert_eq!(super::group_signature(&rows), signature);
    let [first, second] = &mut rows;
    std::mem::swap(&mut first.1, &mut second.1);
    assert_ne!(super::group_signature(&rows), signature);
}

/// A report move that adds one deal to strategy A recounts A alone; B keeps its count, and a
/// strategy gone from the scope loses its count.
#[test]
fn a_report_move_recounts_only_the_strategies_whose_deals_changed() {
    let mut pass = ReadyPass::default();
    let none = HashSet::new();
    let first = group_by_strategy(vec![deal(1, 1, 1), deal(2, 2, 1)], &HashMap::new(), &[]);
    let (seq, progress) = pass.begin(key(1, 1), Instant::now());
    assert_eq!(
        pass.recount_set(&first, None, &progress),
        None,
        "a whole pass"
    );
    let counts = HashMap::from([
        ("1@1".to_string(), ready(3, 3)),
        ("2@1".to_string(), ready(40, 40)),
    ]);
    assert_eq!(pass.land(seq, Ok(Some(counts))), (true, false));

    let moved = key(1, 2);
    let stale = pass.stale_strategies(&moved, &none, 0).expect("same scope");
    assert!(stale.is_empty());
    assert!(!pass.stands(&moved, Some(&stale)), "the deals must be read");
    let (seq, progress) = pass.start(moved, Instant::now(), Some(&stale));
    let second = group_by_strategy(
        vec![deal(1, 1, 1), deal(3, 1, 1), deal(2, 2, 1)],
        &HashMap::new(),
        &[],
    );
    let recount = pass.recount_set(&second, Some(&stale), &progress);
    assert_eq!(recount, Some(HashSet::from(["1@1".to_string()])));
    assert_eq!(progress.counts(), (1, 2), "B kept, A owed");
    let counts = HashMap::from([("1@1".to_string(), ready(5, 5))]);
    assert_eq!(pass.land(seq, Ok(Some(counts))), (true, false));
    assert_eq!(pass.counts["1@1"].fit, 5);
    assert_eq!(pass.counts["2@1"].fit, 40, "B's readiness kept");

    let moved = key(1, 3);
    let stale = pass.stale_strategies(&moved, &none, 0).expect("same scope");
    let (_, progress) = pass.start(moved, Instant::now(), Some(&stale));
    let third = group_by_strategy(vec![deal(1, 1, 1), deal(3, 1, 1)], &HashMap::new(), &[]);
    assert_eq!(
        pass.recount_set(&third, Some(&stale), &progress),
        Some(HashSet::new()),
        "nothing changed for A"
    );
    assert!(!pass.counts.contains_key("2@1"), "B left the scope");
}

/// An unchanged report whose verdict deadline passes recounts the affected strategy, once.
#[test]
fn a_passed_verdict_deadline_recounts_its_strategy() {
    let mut pass = ReadyPass::default();
    let none = HashSet::new();
    let (seq, progress) = pass.begin(key(1, 1), Instant::now());
    progress.settle("1@1".to_string(), Some(1_000), true);
    progress.settle("2@1".to_string(), None, true);
    let counts = HashMap::from([
        ("1@1".to_string(), ready(3, 3)),
        ("2@1".to_string(), ready(40, 40)),
    ]);
    assert_eq!(pass.land(seq, Ok(Some(counts))), (true, false));
    let early = pass.stale_strategies(&key(1, 1), &none, 999);
    assert!(pass.stands(&key(1, 1), early.as_ref()));
    assert!(!pass.take_due(999));
    assert!(pass.take_due(1_000), "the clock flipped A");
    assert!(!pass.take_due(1_000), "armed once");
    let stale = pass.stale_strategies(&key(1, 1), &none, 1_000);
    assert_eq!(stale, Some(HashSet::from(["1@1".to_string()])));
    assert!(!pass.stands(&key(1, 1), stale.as_ref()));
}

/// A refused row waiting on an archive retry is due at its retry; a settled row never.
#[test]
fn verdict_deadline_is_the_next_archive_retry() {
    use moon_core::market::trade_replay::TickStatus;
    let row = |tape| DealRow {
        deal: deal(1, 1, 1),
        tape,
        verdict: None,
        address: None,
        ticks: None,
        entry_line: None,
        held: None,
    };
    let pending = row(TapeStatus::Refused(TickStatus::ArchivePending {
        retry_at_ms: 500,
    }));
    assert_eq!(verdict_deadline(&[pending], 0, 30), Some(500));
    let passed = row(TapeStatus::Refused(TickStatus::ArchivePending {
        retry_at_ms: 500,
    }));
    assert_eq!(verdict_deadline(&[passed], 600, 30), None);
    assert_eq!(verdict_deadline(&[row(TapeStatus::NoAddress)], 0, 30), None);
}

/// A missing row's verdict moves with the clock too (its window falls out of retention, or a
/// short tail stops being fillable): the deadline names that edge, the card's own rule.
#[test]
fn verdict_deadline_names_a_missing_rows_retention_edge() {
    let row = DealRow {
        deal: deal(1, 1, 1),
        tape: TapeStatus::Missing,
        verdict: None,
        address: Some(address()),
        ticks: None,
        entry_line: None,
        held: None,
    };
    let now_ms = 2_000;
    let at = verdict_deadline(std::slice::from_ref(&row), now_ms, 30).expect("an edge");
    assert!(at > now_ms);
    assert_eq!(
        super::super::ticks::signature::settled_until(std::slice::from_ref(&row), 30, now_ms),
        at,
        "the card and the list read one rule"
    );
    assert_eq!(
        verdict_deadline(std::slice::from_ref(&row), at, 30).map(|n| n > at),
        Some(true)
    );
}

/// The model margin and the long-position split change every window asked for: a whole pass.
#[test]
fn a_margin_or_long_position_change_restarts() {
    // Two finished passes' worth of keys outgrow the default test stack in a debug build.
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(margin_or_long_position_change_restarts)
        .expect("spawn")
        .join()
        .expect("no panic");
}

fn margin_or_long_position_change_restarts() {
    let pass = finished();
    let none = HashSet::new();
    for sample in [
        SamplePolicy {
            margin_ms: 5_000,
            ..key(1, 1).sample
        },
        SamplePolicy {
            long_position_ms: 60_000,
            ..key(1, 1).sample
        },
    ] {
        let moved = ReadyKey {
            sample,
            ..key(1, 1)
        };
        assert!(key(1, 1).restarts(&moved));
        assert_eq!(pass.stale_strategies(&moved, &none, 0), None);
    }
}

/// A strategy whose held reads did not all settle keeps no signature: the next pass recounts
/// it although its deals did not move, and its deadline asks again soon.
#[test]
fn an_unsettled_read_keeps_its_strategy_stale() {
    let mut pass = ReadyPass::default();
    let none = HashSet::new();
    let groups = group_by_strategy(vec![deal(1, 1, 1), deal(2, 2, 1)], &HashMap::new(), &[]);
    let (seq, progress) = pass.begin(key(1, 1), Instant::now());
    assert_eq!(pass.recount_set(&groups, None, &progress), None);
    progress.settle("1@1".to_string(), Some(5_000), false);
    progress.settle("2@1".to_string(), None, true);
    let counts = HashMap::from([
        ("1@1".to_string(), ready(0, 0)),
        ("2@1".to_string(), ready(40, 40)),
    ]);
    assert_eq!(pass.land(seq, Ok(Some(counts))), (true, false));
    assert_eq!(pass.next_deadline(), Some(5_000));
    let moved = key(1, 2);
    let stale = pass.stale_strategies(&moved, &none, 0).expect("same scope");
    let (_, progress) = pass.start(moved, Instant::now(), Some(&stale));
    assert_eq!(
        pass.recount_set(&groups, Some(&stale), &progress),
        Some(HashSet::from(["1@1".to_string()])),
        "the unsettled strategy is owed a recount, the settled one stands"
    );
}

/// A count of unsettled rows arms the retry deadline from the pipeline itself.
#[test]
fn the_pipeline_reports_unsettled_reads() {
    let groups = vec![("1@1".to_string(), vec![(deal(1, 1, 1), Some(address()))])];
    let progress = ReadyProgress::default();
    count_strategies(
        groups,
        |targets| Fetched {
            settled: Default::default(),
            ..fake_fetch(targets)
        },
        fake_replay,
        &progress,
        limits(4),
        0,
        30,
    )
    .expect("not cancelled");
    let deadlines = progress.drain_deadlines();
    assert_eq!(deadlines.len(), 1);
    assert!(!deadlines[0].2, "not settled");
    assert!(deadlines[0].1.is_some_and(|at| at <= 5_000), "retried soon");
}

/// A completed read for one record cannot settle another record on the same core, even if a
/// normal report uid with that second record's number was also read.
#[test]
fn readiness_retries_an_unsettled_record_without_a_report_uid() {
    let mut first = deal(0, 1, 1);
    first.record_id = 91;
    let mut second = first.clone();
    second.record_id = 92;
    let reported = deal(92, 1, 1);
    let settled = HashSet::from([first.key(), reported.key()]);
    let rows = [first, second, reported]
        .into_iter()
        .map(|deal| (deal, Some(address())))
        .collect();
    let progress = ReadyProgress::default();
    count_strategies(
        vec![("1@1".into(), rows)],
        |targets| Fetched {
            settled: settled.clone(),
            ..fake_fetch(targets)
        },
        fake_replay,
        &progress,
        limits(4),
        0,
        30,
    )
    .expect("not cancelled");
    let deadlines = progress.drain_deadlines();
    assert_eq!(deadlines.len(), 1);
    assert!(!deadlines[0].2);
    assert!(deadlines[0].1.is_some_and(|at| at <= 5_000));
}

/// A calibration move changes the signature of the groups on that core only, and makes the
/// finished counts read the deals again.
#[test]
fn a_calibration_move_recounts_the_cores_groups() {
    let on = |core: u64| group_by_strategy(vec![deal(1, 1, core)], &HashMap::new(), &[]);
    let (calibrated, other) = (on(9_301), on(9_302));
    let before = (
        super::group_signature(&calibrated[0].1),
        super::group_signature(&other[0].1),
    );
    super::super::ticks::lags::set_for_test(9_301, 120.0);
    assert_ne!(super::group_signature(&calibrated[0].1), before.0);
    assert_eq!(super::group_signature(&other[0].1), before.1);
    let pass = finished();
    let moved = ReadyKey {
        calibration_rev: 1,
        ..key(1, 1)
    };
    let stale = pass.stale_strategies(&moved, &HashSet::new(), 0);
    assert!(!moved.restarts(&key(1, 1)));
    assert!(
        !pass.stands(&moved, stale.as_ref()),
        "the deals must be read"
    );
    let catalog = ReadyKey {
        addresses_rev: 7,
        ..key(1, 1)
    };
    assert!(!pass.stands(&catalog, stale.as_ref()), "an address landed");
}

/// "Recount on request only": once a pass has counted a scope, a report, tape or refusal move
/// recounts nothing; a new scope, a core's catalog, a failed pass and a recount asked for by
/// hand still do. Breaks when the switch stops holding the column (it then recounts the whole
/// list on every closed trade) or when it holds what the card cannot say it is behind on (the
/// column would describe the previous scope, or stay unread with no Refresh).
#[test]
fn recount_on_request_holds_the_column_only_against_moves_of_the_same_scope() {
    let mut pass = ReadyPass::default();
    let first = key(1, 1);
    assert!(
        !pass.held_on_request(true, &first),
        "no pass has counted the scope yet"
    );
    let _ = pass.begin(first, Instant::now());
    let mut moved = key(1, 2);
    moved.tape_rev = 7;
    moved.refusal_revision = 3;
    assert!(pass.held_on_request(true, &moved), "a report or tape move");
    assert!(!pass.held_on_request(false, &moved), "the switch is off");
    assert!(!pass.held_on_request(true, &key(2, 2)), "a new scope");
    let mut picked = moved;
    picked.selection = super::selection_signature(&[(7, Some(1))]);
    assert!(
        !pass.held_on_request(true, &picked),
        "another selection is counted afresh"
    );
    assert_eq!(
        super::selection_signature(&[(7, Some(1)), (3, None)]),
        super::selection_signature(&[(3, None), (7, Some(1))]),
        "the order rows were picked in is not a new selection"
    );
    assert_ne!(
        super::selection_signature(&[]),
        0,
        "0 stands for the whole list, which a selection never is"
    );
    let mut catalog = moved;
    catalog.addresses_rev = 1;
    assert!(
        !pass.held_on_request(true, &catalog),
        "a core's catalog resolves rows the pass could not place"
    );
    pass.run = ReadyRun::Failed {
        fail: moon_core::db::ReadFail::NotReady,
        retrying: false,
    };
    assert!(
        !pass.held_on_request(true, &moved),
        "a failed pass holds nothing"
    );
    pass.run = ReadyRun::Done;
    pass.recount_asked = true;
    assert!(
        !pass.held_on_request(true, &moved),
        "a recount asked for by hand"
    );
}

/// Counting the selected strategies alone, a row without a count was never examined: it reads
/// pending, never "no tape", and the "Tuning" filter — which would hide every row still to be
/// picked — is off. Nothing selected retires every count and the pass, once. Breaks when an
/// uncounted row is judged again, or when the filter returns under the switch.
#[test]
fn selective_counts_judge_no_row_they_did_not_count() {
    let mut pass = ReadyPass::default();
    let (_seq, _progress) = pass.begin(key(1, 1), Instant::now());
    pass.run = ReadyRun::Done;
    assert_eq!(pass.view_missing(), ReadyClass::NoTape, "a whole-list pass");
    assert_eq!(pass.filter(true), ReadyFilter::Can);

    pass.selective = true;
    assert_eq!(pass.view_missing(), ReadyClass::Pending);
    assert_eq!(pass.class("9@9"), ReadyClass::Pending);
    assert_eq!(pass.filter(true), ReadyFilter::All);
    assert!(pass.empty_face(pass.filter(true)).is_none());

    // A selected strategy the pass found no trade for was examined: the card's empty sample.
    let (seq, _progress) = pass.begin(key(1, 2), Instant::now());
    pass.counted_selection = ["5@1".to_string()].into();
    let _ = pass.land(seq, Ok(Some(HashMap::new())));
    assert_eq!(pass.class("5@1"), ReadyClass::NoTape);
    assert_eq!(pass.class("9@9"), ReadyClass::Pending, "never selected");

    let generation = pass.generation;
    pass.retire_counts();
    assert!(matches!(pass.run, ReadyRun::Idle));
    assert!(pass.ran.is_none() && pass.launched.is_none() && pass.counts.is_empty());
    assert!(pass.counted_selection.is_empty());
    assert_ne!(pass.generation, generation, "the list re-sorts once");
    let generation = pass.generation;
    pass.retire_counts();
    assert_eq!(pass.generation, generation, "and not on every render after");
}

/// The two guards that keep the whole list from being replayed under the switch: none selected
/// arms nothing, and a pass whose selection emptied meanwhile reads nothing — an empty strategy
/// scope reads every strategy. Breaks when either guard is dropped.
#[test]
fn recount_on_request_never_reads_the_whole_list() {
    let source = include_str!("../ready.rs");
    let ensure = source
        .split("fn ensure_ready_pass(")
        .nth(1)
        .expect("ensure_ready_pass");
    assert!(ensure.contains(
        "self.ticks.manual_refresh && self.visible_target_count(self.read_core_ids()) == 0"
    ));
    assert!(ensure.contains("self.ready.retire_counts();"));
    let run = source
        .split("fn run_ready_pass(")
        .nth(1)
        .expect("run_ready_pass");
    assert!(run.contains("self.tuner_query()"));
    assert!(run.contains("if self.ticks.manual_refresh && q.strategies.is_empty()"));
}

/// Navigation uses this one hook both when switching modes and when leaving Strategies.
/// A separate pass-level test cannot catch a disconnected hook in the live view.
#[test]
fn hidden_readiness_is_retired_at_the_shared_navigation_boundary() {
    let retirement = include_str!("../mod.rs")
        .split_once("fn retire_hidden_tuner_reads(")
        .expect("shared mode and tab retirement")
        .1
        .split_once("\n    }")
        .expect("retirement boundary")
        .0;
    assert!(
        retirement.contains("self.ready.leave_axis(&mut self.latest_reads);"),
        "the readiness pass still owns its replay and delayed launches after navigation"
    );
    let invalidation = include_str!("../../load.rs")
        .split_once("fn invalidate_strategy_scope(")
        .expect("shared strategy scope")
        .1
        .split_once("\n    }")
        .expect("scope boundary")
        .0;
    assert!(
        invalidation.contains("self.ready.invalidate(&mut self.latest_reads);"),
        "a fresh cache hit can skip a hand-made reload after a hidden scope change"
    );
}

/// Only the untouched filter may show uncounted rows. Keep them through the debounce until
/// the first verdict arrives, and never describe a paused pass as counting strategies.
#[test]
fn automatic_readiness_waits_for_tape_without_hiding_uncounted_rows() {
    let executor = gpui::BackgroundExecutor::new(Arc::new(gpui::TestDispatcher::new(0)));
    let pending = || executor.spawn(std::future::pending::<()>());
    let same = key(1, 1);
    let mut reads = LatestReads::default();
    let mut pass = ReadyPass {
        launched: Some(same),
        launch_task: Some(pending()),
        ..ReadyPass::default()
    };
    assert_eq!(pass.filter(true), ReadyFilter::Can);
    assert!(pass.pause_for_tape(&mut reads, false, || true, pending));
    assert!(pass.launch_task.is_none() && pass.launched.is_none());
    assert!(pass.waiting_for_tape() && pass.fraction().is_none());
    assert_eq!(pass.filter(true), ReadyFilter::All);
    assert!(pass.chosen.is_none());
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        let (text, warn) = pass.status(0, 10).unwrap();
        assert!(!warn && !text.is_empty() && !text.contains("analytics."));
        assert_eq!(
            text,
            rust_i18n::t!("analytics.ready.waiting_tape").to_string()
        );
        assert_ne!(text, rust_i18n::t!("analytics.ready.computing").to_string());
    }

    pass.chosen = Some(ReadyFilter::Can);
    assert!(pass.pause_for_tape(&mut reads, false, || true, || panic!("duplicate timer")));
    assert_eq!(pass.filter(true), ReadyFilter::Can);
    assert!(matches!(
        pass.empty_face(pass.filter(true)),
        Some(super::AutoEmpty::Computing)
    ));
    pass.chosen = None;
    assert!(!pass.pause_for_tape(&mut reads, false, || false, pending));
    assert!(pass.status(0, 10).is_none());
    assert_eq!(pass.filter(true), ReadyFilter::All);
    let (seq, progress) = pass.begin(same, Instant::now());
    assert_eq!(pass.filter(true), ReadyFilter::All);
    let fit = Readiness::min();
    progress.push("1@1".into(), ready(fit, fit));
    assert!(pass.absorb(seq));
    assert_eq!(pass.filter(true), ReadyFilter::Can);
}

/// Tape work interrupts both stages of automatic counting. An unchanged revision still needs
/// a fresh pass after interruption, but a completed pass can keep its incremental index.
#[test]
fn interrupted_readiness_resumes_without_a_filing_and_keeps_visible_counts() {
    let executor = gpui::BackgroundExecutor::new(Arc::new(gpui::TestDispatcher::new(0)));
    let pending = || executor.spawn(std::future::pending::<()>());
    let same = key(1, 1);
    let now = Instant::now();
    let mut reads = LatestReads::default();
    let search = reads.replace(&[ReadLane::TicksSearch]);
    let token = reads.replace(&[ReadLane::TicksReady]);
    let mut pass = ReadyPass::default();
    let (old, progress) = pass.begin(same, now);
    let fit = Readiness::min();
    progress.push("1@1".into(), ready(fit, fit));
    assert!(pass.absorb(old));
    pass.ticker = Some(pending());
    pass.queued = true;
    assert!(pass.pause_for_tape(&mut reads, false, || true, pending));
    assert!(token.is_cancelled() && progress.is_cancelled());
    assert!(!search.is_cancelled() && !reads.contains(ReadLane::TicksReady));
    assert!(pass.ticker.is_none() && !pass.queued && pass.launched.is_none());
    assert_eq!(pass.class("1@1"), ReadyClass::Can { fit });
    assert_eq!(pass.filter(true), ReadyFilter::Can);
    assert!(!pass.pause_for_tape(&mut reads, false, || false, pending));
    assert!(pass.stale_strategies(&same, &HashSet::new(), 0).is_none());
    assert_eq!(pass.delay(&same, now), LAUNCH_DEBOUNCE);
    let (seq, progress) = pass.begin(same, now);
    assert_eq!(pass.land(old, Ok(Some(HashMap::new()))), (false, false));
    assert_eq!(pass.class("1@1"), ReadyClass::Can { fit });
    progress.wait_on("1@1", market("XALPHA"));
    let counts = HashMap::from([("1@1".into(), ready(fit, fit))]);
    assert!(pass.land(seq, Ok(Some(counts.clone()))).0);

    pass.deadline_task = Some(pending());
    assert!(pass.pause_for_tape(&mut reads, false, || true, pending));
    assert!(pass.deadline_task.is_none());
    assert!(!pass.pause_for_tape(&mut reads, false, || false, pending));
    assert_eq!(pass.counts, counts);
    let stale = pass.stale_strategies(&same, &HashSet::new(), 0);
    assert!(pass.stands(&same, stale.as_ref()));
    assert_eq!(
        pass.stale_strategies(&same, &HashSet::from([market("XALPHA")]), 0),
        Some(HashSet::from(["1@1".into()]))
    );
}

/// An explicit selection keeps working during download. It does not own a tape watcher.
#[test]
fn on_request_readiness_is_independent_of_tape_activity() {
    let mut pass = ReadyPass {
        selective: true,
        ..ReadyPass::default()
    };
    let mut reads = LatestReads::default();
    let token = reads.replace(&[ReadLane::TicksReady]);
    let mut selected = key(1, 1);
    selected.selection = 7;
    let (seq, progress) = pass.begin(selected, Instant::now());
    assert!(!pass.pause_for_tape(
        &mut reads,
        true,
        || panic!("manual work should not poll"),
        || panic!("manual work should not wait")
    ));
    assert!(!token.is_cancelled() && !progress.is_cancelled());
    assert!(!pass.waiting_for_tape());
    assert!(pass.land(seq, Ok(Some(HashMap::new()))).0);
    assert!(pass.held_on_request(true, &selected));
}

/// Drive the actual timer through a busy interval and a silent stop. Leaving the axis must
/// also release a watcher armed before the very first launch.
#[test]
fn the_tape_watcher_sleeps_between_polls_and_drops_with_the_axis() {
    let executor = gpui::BackgroundExecutor::new(Arc::new(gpui::TestDispatcher::new(0)));
    let polls = Arc::new(AtomicUsize::new(0));
    let watcher = || {
        let clock = executor.clone();
        let polls = polls.clone();
        executor.spawn(async move {
            super::wait_for_tape_idle(&clock, || polls.fetch_add(1, Ordering::Relaxed) == 0).await;
        })
    };
    let mut pass = ReadyPass::default();
    let mut reads = LatestReads::default();
    assert!(pass.pause_for_tape(&mut reads, false, || true, watcher));
    executor.advance_clock(super::TAPE_RECHECK);
    assert_eq!(polls.load(Ordering::Relaxed), 1);
    assert!(!pass.tape_wait.as_ref().unwrap().is_ready());
    executor.advance_clock(super::TAPE_RECHECK);
    assert_eq!(polls.load(Ordering::Relaxed), 2);
    assert!(pass.tape_wait.as_ref().unwrap().is_ready());

    // Tape resumed before the notified frame. Replace the completed watcher, then navigate.
    assert!(pass.pause_for_tape(&mut reads, false, || true, watcher));
    executor.advance_clock(Duration::ZERO);
    pass.leave_axis(&mut reads);
    assert!(!pass.waiting_for_tape());
    assert_eq!(pass.filter(true), ReadyFilter::Can);
    executor.advance_clock(super::TAPE_RECHECK);
    assert_eq!(polls.load(Ordering::Relaxed), 2);
}

/// Cancelling the worker alone lets a late reply masquerade as the next pass on a rapid return.
#[test]
fn hidden_readiness_stops_the_worker_and_rejects_late_answers() {
    let mut reads = LatestReads::default();
    let token = reads.replace(&[ReadLane::TicksReady]);
    let search = reads.replace(&[ReadLane::TicksSearch]);
    let mut pass = ReadyPass::default();
    let same = key(1, 1);
    let now = Instant::now();
    let (old, progress) = pass.begin(same, now);
    let fit = Readiness::min();
    progress.push("1@1".into(), ready(fit, fit));
    assert!(pass.absorb(old));
    assert_eq!(pass.class("1@1"), ReadyClass::Can { fit });
    pass.queued = true;
    pass.ticker = Some(gpui::Task::ready(()));
    pass.leave_axis(&mut reads);

    assert!(token.is_cancelled() && !reads.contains(ReadLane::TicksReady));
    assert!(progress.is_cancelled());
    assert!(!search.is_cancelled());
    assert!(pass.ticker.is_none() && !pass.queued);
    assert_eq!(pass.class("1@1"), ReadyClass::Pending);
    assert!(!pass.held_on_request(true, &same));
    assert_eq!(pass.delay(&same, now), LAUNCH_DEBOUNCE);
    assert_eq!(pass.land(old, Ok(Some(HashMap::new()))), (false, false));

    let next = reads.replace(&[ReadLane::TicksReady]);
    let (seq, _) = pass.begin(same, now);
    reads.finish(&token);
    assert!(reads.contains(ReadLane::TicksReady) && !next.is_cancelled());
    assert_eq!(pass.land(old, Ok(None)), (false, false));
    assert!(pass.land(seq, Ok(Some(HashMap::new()))).0);
}

/// A pending launch may be the first debounce, a busy retry or a throttled recount. Only the
/// latter has certified counts. A return must still notice expiry and any new filing.
#[test]
fn hidden_readiness_drops_timers_and_reuses_only_settled_counts() {
    let executor = gpui::BackgroundExecutor::new(Arc::new(gpui::TestDispatcher::new(0)));
    let pending = || executor.spawn(std::future::pending::<()>());
    let mut reads = LatestReads::default();
    let same = key(1, 1);
    let mut retry = ReadyPass::default();
    let (seq, _) = retry.begin(same, Instant::now());
    let busy = moon_core::db::ReadFail::failed(
        moon_core::db::FailKind::Busy,
        "busy",
        "replica",
        "readiness",
        moon_core::db::FailCode::None,
    );
    assert_eq!(retry.land(seq, Err(busy)), (true, true));
    for mut pass in [ReadyPass::default(), retry] {
        pass.launched = Some(same);
        pass.launch_task = Some(pending());
        pass.leave_axis(&mut reads);
        assert!(pass.launch_task.is_none() && pass.launched.is_none());
        assert!(pass.stale_strategies(&same, &HashSet::new(), 0).is_none());
    }

    let mut pass = ReadyPass::default();
    let (seq, progress) = pass.begin(same, Instant::now());
    progress.wait_on("1@1", market("XALPHA"));
    progress.settle("2@1".into(), Some(1_000), true);
    let fit = Readiness::min();
    let counts = HashMap::from([
        ("1@1".into(), ready(fit, fit)),
        ("2@1".into(), ready(fit + 1, fit + 1)),
    ]);
    assert!(pass.land(seq, Ok(Some(counts.clone()))).0);
    pass.launched = Some(key(1, 2));
    pass.launch_task = Some(pending());
    pass.deadline_task = Some(pending());
    pass.leave_axis(&mut reads);
    assert!(pass.launch_task.is_none() && pass.deadline_task.is_none());
    assert!(pass.launched.is_none());
    let stale = pass.stale_strategies(&same, &HashSet::new(), 0);
    assert!(pass.stands(&same, stale.as_ref()));
    assert_eq!(pass.counts, counts);
    assert!(pass.take_due(1_000));
    let filed = HashSet::from([market("XALPHA")]);
    assert_eq!(
        pass.stale_strategies(&same, &filed, 1_000),
        Some(HashSet::from(["1@1".into(), "2@1".into()]))
    );
    pass.invalidate(&mut reads);
    assert!(pass.stale_strategies(&same, &HashSet::new(), 0).is_none());
}

/// A finished selective pass stays held on return unless a refresh was requested. A selection
/// changed on another axis must lose the old count before the next debounce starts.
#[test]
fn hidden_readiness_remembers_an_armed_manual_refresh_only() {
    let mut pass = ReadyPass {
        selective: true,
        ..Default::default()
    };
    let mut reads = LatestReads::default();
    let first = ReadyKey {
        selection: super::selection_signature(&[(1, Some(1))]),
        ..key(1, 1)
    };
    let moved = ReadyKey {
        report_gen: 2,
        ..first
    };
    let (seq, _) = pass.begin(first, Instant::now());
    let fit = Readiness::min();
    let counts = HashMap::from([("1@1".into(), ready(fit, fit))]);
    assert!(pass.land(seq, Ok(Some(counts))).0);
    pass.launch_task = Some(gpui::Task::ready(()));
    pass.leave_axis(&mut reads);
    pass.resume_for(&moved);
    assert!(pass.held_on_request(true, &moved));

    let executor = gpui::BackgroundExecutor::new(Arc::new(gpui::TestDispatcher::new(0)));
    pass.launched = Some(moved);
    pass.launch_task = Some(executor.spawn(std::future::pending::<()>()));
    pass.leave_axis(&mut reads);
    assert!(pass.launch_task.is_none());
    assert!(!pass.held_on_request(true, &moved));
    assert_eq!(pass.class("1@1"), ReadyClass::Can { fit });
    pass.resume_for(&ReadyKey {
        selection: super::selection_signature(&[(2, Some(1))]),
        ..moved
    });
    assert_eq!(pass.class("1@1"), ReadyClass::Pending);
    assert!(matches!(pass.run, ReadyRun::Idle));
}

/// A civil-day rollover and a remapped report clock can both leave the manual scope unchanged.
fn strategy_windows() -> (Query, [Query; 2]) {
    use moon_core::db::{OffsetSegment, ReportAxis};

    let today = Query {
        from: 86_400,
        to: 172_800,
        ..Query::default()
    };
    let mut tomorrow = today.clone();
    tomorrow.from += 86_400;
    tomorrow.to += 86_400;
    let mut shifted = today.clone();
    shifted.axis = ReportAxis::from_measured(
        HashMap::from([(
            1,
            vec![OffsetSegment {
                from_utc: 1,
                offset_secs: 3_600,
            }],
        )]),
        jiff::tz::TimeZone::UTC,
    );
    (today, [tomorrow, shifted])
}

/// Keep publication changes independent of the clock and the calendar.
fn strategy_snapshot(query: &Query, revision: u64) -> CacheKey {
    CacheKey::strategies(
        query,
        None,
        CacheRevisions {
            reports: revision,
            valuation: revision,
            read_state: Some(1),
            valuation_attachment: Some(1),
            ..Default::default()
        },
    )
}

/// A new report or rate still permits partial recounts after navigating away and back.
#[test]
fn hidden_readiness_checks_the_resolved_window_without_losing_incremental_reuse() {
    let (today, windows) = strategy_windows();
    let previous = strategy_snapshot(&today, 0);
    for window in windows {
        let mut reads = LatestReads::default();
        let mut auto = super::AutoPicks::default();
        let mut pass = ReadyPass::default();
        let (seq, _) = pass.begin(key(1, 1), Instant::now());
        assert!(pass.land(seq, Ok(Some(HashMap::new()))).0);
        pass.leave_axis(&mut reads);
        let pick_key = super::super::auto_picks::AutoKey {
            scope_gen: 0,
            lists_gen: 0,
            cfg: Default::default(),
        };
        let (seq, _) = auto.begin(pick_key);
        assert!(auto.land(seq, 30, Ok(Some(HashMap::new()))).0);
        pass.check_scope(
            &previous,
            &strategy_snapshot(&today, 1),
            &mut auto,
            &mut reads,
        );
        assert_eq!(auto.ran, Some(pick_key));
        let none = HashSet::new();
        let same = key(1, 1);
        let stale = pass.stale_strategies(&same, &none, 0);
        assert!(pass.stands(&same, stale.as_ref()), "no replay on return");
        let report = key(1, 2);
        let stale = pass.stale_strategies(&report, &none, 0);
        assert_eq!(stale, Some(HashSet::new()), "the report can be diffed");
        assert!(!pass.stands(&report, stale.as_ref()), "re-read the deals");
        pass.check_scope(
            &previous,
            &strategy_snapshot(&window, 1),
            &mut auto,
            &mut reads,
        );
        assert!(auto.ran.is_none() && auto.launched.is_none());
        assert!(pass.stale_strategies(&report, &none, 0).is_none());
        assert_eq!(pass.view_missing(), ReadyClass::Pending);
    }
}

/// The selected rows can remain on screen across a new day or axis. A completed pass still
/// has a launch key there. Neither mode may keep its counts just because that key is unchanged.
#[test]
fn visible_readiness_retires_held_counts_when_the_resolved_window_changes() {
    let (today, windows) = strategy_windows();
    let previous = strategy_snapshot(&today, 0);
    let publication = strategy_snapshot(&today, 1);
    let fit = Readiness::min();
    for window in windows {
        let current = strategy_snapshot(&window, 0);
        let range = (window.from, window.to);
        assert!(publication.same_window(&today.axis, (today.from, today.to)));
        assert!(!previous.same_window(&window.axis, range));
        assert!(current.same_window(&window.axis, range));
        for manual in [false, true] {
            let mut reads = LatestReads::default();
            let mut auto = super::AutoPicks::default();
            let mut pass = ReadyPass {
                selective: manual,
                ..ReadyPass::default()
            };
            let mut same = key(1, 1);
            if manual {
                same.selection = 7;
            }
            let (seq, _) = pass.begin(same, Instant::now());
            let counts = HashMap::from([("1@1".into(), ready(fit, fit))]);
            assert!(pass.land(seq, Ok(Some(counts))).0);
            pass.check_scope(&previous, &publication, &mut auto, &mut reads);
            assert_eq!(pass.launched, Some(same));
            assert_eq!(pass.class("1@1"), ReadyClass::Can { fit });
            assert_eq!(pass.held_on_request(manual, &same), manual);

            pass.check_scope(&previous, &current, &mut auto, &mut reads);
            assert!(pass.launched.is_none() && pass.ran.is_none());
            assert_eq!(pass.class("1@1"), ReadyClass::Pending);
            assert!(!pass.held_on_request(manual, &same));
            assert_eq!(pass.delay(&same, Instant::now()), LAUNCH_DEBOUNCE);
        }
    }
}

/// A writer refresh can move the clock while the worker still owns a database read. Its late
/// completion must not answer for the new window or cancel the explicit search.
#[test]
fn visible_readiness_cancels_the_old_window_and_rejects_late_answers() {
    let (today, windows) = strategy_windows();
    let previous = strategy_snapshot(&today, 0);
    for window in windows {
        let mut reads = LatestReads::default();
        let mut auto = super::AutoPicks::default();
        let token = reads.replace(&[ReadLane::TicksReady]);
        let search = reads.replace(&[ReadLane::TicksSearch]);
        let mut pass = ReadyPass::default();
        let same = key(1, 1);
        let (old, progress) = pass.begin(same, Instant::now());
        pass.queued = true;
        pass.check_scope(
            &previous,
            &strategy_snapshot(&today, 1),
            &mut auto,
            &mut reads,
        );
        assert!(!token.is_cancelled() && !progress.is_cancelled() && pass.queued);

        pass.check_scope(
            &previous,
            &strategy_snapshot(&window, 0),
            &mut auto,
            &mut reads,
        );
        assert!(token.is_cancelled() && progress.is_cancelled());
        assert!(!reads.contains(ReadLane::TicksReady) && !pass.queued);
        assert!(!search.is_cancelled() && reads.contains(ReadLane::TicksSearch));
        let (fresh, _) = pass.begin(same, Instant::now());
        assert_eq!(pass.land(old, Ok(Some(HashMap::new()))), (false, false));
        assert!(pass.land(fresh, Ok(Some(HashMap::new()))).0);
    }
}

/// Two strategies share a delisted coin. Only a filing on the right venue under a possible
/// spelling should re-resolve them, and a refusal is not a filing.
#[test]
fn first_archive_filing_can_resolve_a_missing_address() {
    let mut pass = finished();
    let names = HashMap::from([(
        (1, "XALPHA".into()),
        vec![market("XALPHA_USDT"), market("XALPHAUSDT")],
    )]);
    let deals = [deal(1, 1, 1), deal(2, 2, 1), deal(3, 3, 2)];
    pass.archive = super::archive_watch(&deals, &names);
    let moved = ReadyKey {
        tape_rev: 10,
        ..key(1, 1)
    };
    let other = HashSet::from([("EXB".into(), "XALPHAUSDT".into()), market("XBETAUSDT")]);
    let stale = pass.stale_strategies(&moved, &other, 0);
    assert!(pass.stands(&moved, stale.as_ref()));
    for candidate in ["XALPHA_USDT", "XALPHAUSDT"] {
        let filed = HashSet::from([market(candidate)]);
        assert_eq!(
            pass.stale_strategies(&moved, &filed, 0),
            Some(HashSet::from(["1@1".into(), "2@1".into()]))
        );
        assert!(pass.trading_on(&filed).is_empty());
    }
    pass.retire_counts();
    assert!(pass.archive.is_empty());
}
