use super::super::columns::{COL_HELD, COL_MODEL, COL_PROFIT, COL_RESULT, COL_TAPE, COL_TIME};
use super::super::state::{DealId, DealKey, DealRow, TapeStatus, TicksData, TicksState};
use super::{order_for, paint_fixed, result_pct};
use crate::analytics::tuner::ticks::tail::Admission;
use moon_core::db::tuner::ticks::{Deal, Deltas, Verdict};
use moon_core::market::trade_replay::TickStatus;

/// Core reach must not change known routeless rows' missing or short-tail offers.
#[test]
fn known_routeless_offers_keep_the_original_rule() {
    use super::super::state::RowAddress;
    use std::sync::Arc;
    let now = 100 * 86_400_000;
    for hours in [1, 49] {
        let mut row = DealRow {
            deal: deal(200, now - hours * 3_600_000, 1.0, 1.01, false),
            tape: TapeStatus::Missing,
            verdict: Some(verdict(Some(true), Some(true))),
            address: Some(Arc::new(RowAddress {
                core_uid: 1,
                venue: Some(moon_core::venue::Venue {
                    brand: moon_core::venue::Brand::Bybit,
                    kind: moon_core::venue::MarketKind::Spot,
                }),
                exchange_key: "synthetic".into(),
                market: "XALPHA".into(),
                btc_market: None,
                tick_value: moon_core::market::trade_replay::venue_caps::TickValue::Base,
            })),
            ticks: None,
            entry_line: None,
            held: Some((30_000, 30_000)),
        };
        assert!(row.fetchable_with(&Admission::at(60, now)));
        row.tape = TapeStatus::Covered;
        assert!(!row.fetchable_with(&Admission::at(60, now)));
        row.tape = TapeStatus::Refused(TickStatus::NoRoute);
        assert!(!row.fetchable_with(&Admission::at(60, now)));
    }
}

/// No-station manual fetch must offer recent core-only holes and reproduced short tails.
#[test]
fn unlisted_manual_fetch_includes_recent_empty_and_short_tail_rows() {
    use super::super::state::RowAddress;
    use std::sync::Arc;
    let now = 100 * 86_400_000;
    let mut row = DealRow {
        deal: deal(200, now - 3_600_000, 1.0, 1.01, false),
        tape: TapeStatus::Missing,
        verdict: None,
        address: Some(Arc::new(RowAddress {
            core_uid: 1,
            venue: None,
            exchange_key: moon_core::fixture::unlisted::EXCHANGE_KEY.into(),
            market: "XALPHA".into(),
            btc_market: None,
            tick_value: moon_core::market::trade_replay::venue_caps::TickValue::Base,
        })),
        ticks: None,
        entry_line: None,
        held: None,
    };
    assert!(row.fetchable_with(&Admission::at(60, now)));
    row.tape = TapeStatus::Covered;
    row.verdict = Some(verdict(Some(true), Some(true)));
    row.held = Some((30_000, 30_000));
    assert!(row.fetchable_with(&Admission::at(60, now)));
    row.held = Some((30_000, 60_000));
    assert!(!row.fetchable_with(&Admission::at(60, now)));
    row.deal.buy_ms = now - 49 * 3_600_000;
    row.deal.close_ms = row.deal.buy_ms + 1_000;
    row.held = Some((30_000, 30_000));
    assert!(!row.fetchable_with(&Admission::at(60, now)));
    row.tape = TapeStatus::Missing;
    assert!(!row.fetchable_with(&Admission::at(60, now)));
}

/// Manual fetch keeps publication waits retryable; automatic reloads wait for the deadline.
#[test]
fn unpublished_rows_are_offered_by_reload_and_marked_fetching() {
    use super::super::state::{RowAddress, RowEdit};
    use std::sync::Arc;
    let mut state = state();
    let row = &mut state.data.data_mut().unwrap().rows[0];
    row.address = Some(Arc::new(RowAddress {
        core_uid: 1,
        venue: Some(moon_core::venue::Venue {
            brand: moon_core::venue::Brand::Bybit,
            kind: moon_core::venue::MarketKind::Futures,
        }),
        exchange_key: "UNIT_01".into(),
        market: "XALPHAUSDT".into(),
        btc_market: None,
        tick_value: moon_core::market::trade_replay::venue_caps::TickValue::Base,
    }));
    row.tape = TapeStatus::Refused(TickStatus::ArchivePending {
        retry_at_ms: 216_000_000,
    });
    assert!(!row.autoload_ready_at(215_999_999));
    assert!(row.autoload_ready_at(216_000_000));
    assert!(row.autoload_ready_at(216_000_001));
    let key = row.deal.key();
    assert_eq!(state.data.data().unwrap().fetchable_at(1000, 60).count(), 1);
    state.edit_rows([(key, RowEdit::MarkFetching)]);
    assert_eq!(
        state.data.data().unwrap().rows[0].tape,
        TapeStatus::Fetching
    );
    state.data.data_mut().unwrap().rows[0].tape = TapeStatus::Refused(TickStatus::NoRoute);
    assert_eq!(
        state
            .data
            .data()
            .unwrap()
            .fetchable_at(300_000_000, 60)
            .count(),
        0
    );
}

/// Reachable archives keep short tails waiting; irrecoverable tails remain usable.
#[test]
fn covered_short_tails_are_fetchable_only_while_a_source_can_extend_them() {
    use super::super::state::RowAddress;
    use std::sync::Arc;
    let now = jiff::Timestamp::now().as_millisecond();
    let day = 86_400_000;
    let mut row = DealRow {
        deal: deal(91, now - 21 * day, 100.0, 101.0, false),
        tape: TapeStatus::Covered,
        verdict: Some(verdict(Some(true), Some(true))),
        address: Some(Arc::new(RowAddress {
            core_uid: 1,
            venue: Some(moon_core::venue::venue(4).expect("futures venue")),
            exchange_key: "EX-XX".into(),
            market: "XALPHAUSDT".into(),
            btc_market: None,
            tick_value: moon_core::market::trade_replay::venue_caps::TickValue::Base,
        })),
        ticks: None,
        entry_line: None,
        held: Some((30_000, 30_000)),
    };
    row.deal.coin = "XALPHA".into();
    assert!(
        super::super::tail::fillable_at(
            row.address.as_ref().unwrap(),
            row.deal.key(),
            row.deal.close_ms,
            30_000,
            now
        ),
        "daily archive beyond REST retention remains reachable while retained"
    );
    assert!(
        row.fetchable_with(&Admission::at(60, now)),
        "old short tails wait for reachable archives"
    );
    let data = TicksData {
        rows: vec![row.clone()].into(),
        ..Default::default()
    };
    assert_eq!(
        data.fetchable_at(now, 60).count(),
        1,
        "an admitted short tail is not counted again as waiting for tape"
    );
    row.held = Some((30_000, 60_000));
    assert!(
        !row.fetchable_with(&Admission::at(60, now)),
        "enough tail needs no refill"
    );
    row.held = Some((30_000, 30_000));
    row.deal.close_ms = now - 400 * day;
    assert!(
        row.fetchable_with(&Admission::at(60, now)),
        "always-on daily archives have no artificial age cutoff"
    );
    row.deal.close_ms = now - 21 * day;
    Arc::make_mut(row.address.as_mut().unwrap()).venue =
        Some(moon_core::venue::venue(8).expect("REST-only venue"));
    row.deal.close_ms = now - 60 * day;
    assert!(
        !row.fetchable_with(&Admission::at(60, now)),
        "unsupported old tape stays excluded"
    );
    let unavailable = TicksData {
        rows: vec![row.clone()].into(),
        ..Default::default()
    };
    assert_eq!(unavailable.fetchable_at(now, 60).count(), 0);
    row.deal.close_ms = now - 60_000;
    Arc::make_mut(row.address.as_mut().unwrap()).venue =
        Some(moon_core::venue::venue(4).expect("futures venue"));
    assert!(
        row.fetchable_with(&Admission::at(60, now)),
        "recent REST tail"
    );
}

/// A held-read started before a fetch must not put its old pad tail back over the extension.
#[test]
fn stale_covered_answers_cannot_shorten_a_refetched_tail() {
    let mut state = state();
    let mut answer = state.data.data().unwrap().rows[1].clone();
    answer.held = Some((30_000, 30_000));
    state.data.data_mut().unwrap().rows[1].held = Some((30_000, 180_000));
    state.update_rows(vec![answer], false);
    assert_eq!(
        state.data.data().unwrap().rows[1].held,
        Some((30_000, 180_000))
    );
}

/// A row covered for its exit alone is missing once its entry is owed again: the stage that
/// judges under the new requirement must fold its "missing" over the old "covered", or ticking
/// an entry field back would leave the Fact column counting deals it no longer holds.
#[test]
fn a_rejudged_stage_can_take_a_rows_coverage_back() {
    let mut state = state();
    assert_eq!(state.data.data().unwrap().rows[1].tape, TapeStatus::Covered);
    let mut answer = state.data.data().unwrap().rows[1].clone();
    answer.tape = TapeStatus::Missing;
    answer.verdict = None;
    state.update_rows(vec![answer.clone()], false);
    assert_eq!(
        state.data.data().unwrap().rows[1].tape,
        TapeStatus::Covered,
        "a read from before a walk does not undo its coverage"
    );
    state.update_rows(vec![answer], true);
    assert_eq!(state.data.data().unwrap().rows[1].tape, TapeStatus::Missing);
}

/// Refills need a visible progress mark, while Stop and reload must restore held pad coverage.
#[test]
fn a_short_tail_progress_mark_restores_covered_on_cancel_and_reload() {
    use super::super::state::RowEdit;
    let mut state = state();
    let trail = i64::from(super::super::tail::effective_s()) * 1_000 - 1;
    state.data.data_mut().unwrap().rows[1].held = Some((30_000, trail));
    let first = (1, DealId::ReportUid(1));
    let second = (1, DealId::ReportUid(2));
    state.edit_rows([
        (second, RowEdit::MarkFetching),
        (first, RowEdit::MarkFetching),
    ]);
    assert_eq!(
        state.data.data().unwrap().rows[1].tape,
        TapeStatus::Fetching
    );
    state.edit_rows([
        (second, RowEdit::UnmarkFetching),
        (first, RowEdit::UnmarkFetching),
    ]);
    assert_eq!(state.data.data().unwrap().rows[1].tape, TapeStatus::Covered);
    assert_eq!(state.data.data().unwrap().rows[0].tape, TapeStatus::Missing);
    state.edit_rows([(second, RowEdit::MarkFetching)]);
    state.invalidate_for_axis();
    assert_eq!(state.data.data().unwrap().rows[1].tape, TapeStatus::Covered);
    assert_eq!(
        state.data.data().unwrap().rows[1].held,
        Some((30_000, trail))
    );
}

/// An old pad-covered read must not undo a terminal refill refusal; newly gained tape may.
#[test]
fn a_stale_covered_read_cannot_reopen_a_refused_short_tail() {
    let mut state = state();
    let mut answer = state.data.data().unwrap().rows[1].clone();
    answer.held = Some((30_000, 30_000));
    let row = &mut state.data.data_mut().unwrap().rows[1];
    row.tape = TapeStatus::Refused(TickStatus::NoTrades);
    row.held = answer.held;
    state.update_rows(vec![answer.clone()], false);
    assert_eq!(
        state.data.data().unwrap().rows[1].tape,
        TapeStatus::Refused(TickStatus::NoTrades)
    );
    answer.held = Some((30_000, 180_000));
    state.update_rows(vec![answer], false);
    assert_eq!(state.data.data().unwrap().rows[1].tape, TapeStatus::Covered);
}

fn deal(uid: i64, buy_ms: i64, buy: f64, sell: f64, short: bool) -> Deal {
    Deal {
        report_uid: uid,
        record_id: 0,
        core_uid: 1,
        core_name: String::new(),
        strategy_id: 1,
        kind: "MoonShot".into(),
        coin: "ACE".into(),
        buy_ms,
        close_ms: buy_ms + 1_000,
        buy_price: buy,
        sell_price: sell,
        spent: 100.0,
        is_short: short,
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

fn verdict(entry: Option<bool>, exit: Option<bool>) -> Verdict {
    Verdict {
        entry,
        entry_dev_pct: None,
        exit,
        exit_dev_pct: None,
        fill: None,
        exit_kind: None,
        line_points: None,
        entry_finding: match entry {
            None => moon_core::db::tuner::ticks::verify::EntryFinding::Fact,
            Some(true) => moon_core::db::tuner::ticks::verify::EntryFinding::Hit,
            Some(false) => moon_core::db::tuner::ticks::verify::EntryFinding::Off,
        },
        exit_finding: match exit {
            None => moon_core::db::tuner::ticks::verify::ExitFinding::Unjudged(
                moon_core::db::tuner::ticks::verify::Unjudged::OtherRule,
            ),
            Some(true) => moon_core::db::tuner::ticks::verify::ExitFinding::Hit,
            Some(false) => moon_core::db::tuner::ticks::verify::ExitFinding::Miss(
                moon_core::db::tuner::ticks::verify::ExitMiss::NoLevel,
            ),
        },
        fill_clock_ms: None,
        rules: moon_core::db::tuner::ticks::verify::RuleFlags::default(),
        stop: moon_core::db::tuner::ticks::verify::StopFacts::default(),
        ticker_phase: None,
    }
}

fn state() -> TicksState {
    let mut rows = vec![
        DealRow {
            deal: deal(1, 3_000, 100.0, 101.0, false),
            tape: TapeStatus::Missing,
            verdict: None,
            address: None,
            ticks: None,
            entry_line: None,
            held: None,
        },
        DealRow {
            deal: deal(2, 1_000, 100.0, 99.0, false),
            tape: TapeStatus::Covered,
            verdict: Some(verdict(Some(true), Some(true))),
            address: None,
            ticks: None,
            entry_line: None,
            held: None,
        },
        DealRow {
            deal: deal(3, 2_000, 100.0, 99.0, true),
            tape: TapeStatus::Refused(TickStatus::NoRoute),
            verdict: Some(verdict(Some(false), None)),
            address: None,
            ticks: None,
            entry_line: None,
            held: None,
        },
    ];
    // Money as the core wrote it, deliberately NOT the sign of the price move: the profit sort
    // must read `profit`, not derive it from the prices.
    for (row, profit) in rows.iter_mut().zip([-3.0, 12.5, 0.0]) {
        row.deal.profit = Some(profit);
    }
    // What the terminal holds around each trade, `(lead, trail)`: the third row has nothing.
    rows[0].held = Some((60_000, 30_000));
    rows[1].held = Some((60_000, 60_000));
    let mut state = TicksState::default();
    // The sorts are exercised over every row; the "fit only" switch has its own test.
    state.only_fit = false;
    state.data.apply(Ok(TicksData {
        rows: rows.into(),
        ..TicksData::default()
    }));
    state.rows_rev = 1;
    state
}

fn uids(state: &mut TicksState) -> Vec<i64> {
    let rows: Vec<i64> = state
        .data
        .data()
        .map(|d| d.rows.iter().map(|r| r.deal.report_uid).collect())
        .unwrap_or_default();
    order_for(state, super::super::tail::effective_s(), 0)
        .iter()
        .map(|&i| rows[i])
        .collect()
}

/// Equal report uids must neither share their plan cells nor compare as the same deal.
#[test]
fn plan_and_sort_keep_each_cores_result() {
    use super::super::PlanCell;
    use super::super::columns::COL_PLAN;

    let mut state = state();
    let data = state.data.data_mut().unwrap();
    for (i, core) in [1, 2, 3].into_iter().enumerate() {
        let deal = &mut data.rows[i].deal;
        deal.core_uid = core;
        deal.report_uid = 7;
    }
    data.rebuild_row_index();
    let first = (1, DealId::ReportUid(7));
    let second = (2, DealId::ReportUid(7));
    let third = (3, DealId::ReportUid(7));
    state.plan = [(first, (4.0, 8.0)), (third, (-1.0, -2.0))].into();
    state.var_stats = Some(Default::default());
    state.sort = Some((COL_PLAN.to_string(), false));
    assert_eq!(order_for(&mut state, 60, 0), [1, 2, 0]);
    assert_eq!(PlanCell::of(&state, first).0, Some(Some((4.0, 8.0))));
    assert_eq!(PlanCell::of(&state, second).0, Some(None));
    assert_eq!(PlanCell::of(&state, third).0, Some(Some((-1.0, -2.0))));
}

#[test]
fn the_default_order_is_newest_entry_first() {
    let mut state = state();
    assert_eq!(state.sort, Some((COL_TIME.to_string(), true)));
    assert_eq!(uids(&mut state), [1, 3, 2]);
}

/// A mixed population separates the six exclusion buckets and the retained-tape requirement.
fn chip_state() -> TicksState {
    let mut state = replayable_state(8);
    let rows = &mut state.data.data_mut().unwrap().rows;
    for index in 0..rows.len() {
        rows[index].held = Some((60_000, 90_000));
    }
    rows[1].tape = TapeStatus::Missing;
    rows[2].held = Some((60_000, 30_000));
    rows[3].deal.gap = Some(moon_core::db::tuner::ticks::gap::TapeGap {
        from_ms: 4_100,
        to_ms: 4_500,
        fact_line: None,
        fact_stop: None,
    });
    rows[4].verdict = Some(verdict(Some(false), Some(true)));
    rows[5].verdict = Some(verdict(Some(true), None));
    rows[6].ticks = None;
    rows[7].tape = TapeStatus::NoAddress;
    state
}

/// Cached display counts must match the original predicates, including discarded retained tape.
#[test]
fn population_counts_match_uncached_rows_and_refresh_on_publication_and_floor() {
    let mut state = chip_state();
    for floor in [60, 120, 30] {
        let admission = Admission::at(floor, 0);
        let data = state.data.data().unwrap();
        let expected_fit = data
            .rows
            .iter()
            .filter(|row| row.fit_with(&admission))
            .count();
        let expected_replayable = data
            .rows
            .iter()
            .filter(|row| row.fit_with(&admission) && row.ticks.is_some())
            .count();
        let expected_ready = super::super::readiness::Readiness::of_rows(&data.rows, 0, floor);
        let counts = super::population_at(&state, floor, 0);
        assert_eq!(counts.fit, expected_fit);
        assert_eq!(counts.readiness.covered, data.covered());
        assert_eq!(counts.replayable, expected_replayable);
        assert_eq!(counts.readiness, expected_ready);
        assert_eq!(super::population_at(&state, floor, 1), counts);
    }
    let before = super::population_at(&state, 60, 0);
    state.data.data_mut().unwrap().rows[0].tape = TapeStatus::Missing;
    state.rows_rev += 1;
    let after = super::population_at(&state, 60, 0);
    assert_eq!(after.fit + 1, before.fit);
    assert_eq!(after.readiness.covered + 1, before.readiness.covered);
}

/// Retention can admit a short tail without a row edit, and a backwards clock must undo it.
#[test]
fn population_cache_tracks_retention_edges_and_clock_reversal() {
    use super::super::state::RowAddress;
    use std::sync::Arc;
    let mut state = replayable_state(1);
    let row = &mut state.data.data_mut().unwrap().rows[0];
    row.address = Some(Arc::new(RowAddress {
        core_uid: 1,
        venue: None,
        exchange_key: "EX-XX".into(),
        market: "XALPHA".into(),
        btc_market: None,
        tick_value: moon_core::market::trade_replay::venue_caps::TickValue::Base,
    }));
    row.held = Some((30_000, 30_000));
    let edge = row.deal.close_ms + 30_000 + moon_core::market::CORE_ARCHIVE_RETENTION_MS;
    assert_eq!(super::population_at(&state, 60, edge).fit, 0);
    assert_eq!(super::population_at(&state, 60, edge + 1).fit, 1);
    assert_eq!(super::population_at(&state, 60, edge).fit, 0);
}

/// Keeping a classification past its exact core-retention edge strands the row outside fit-only.
#[test]
fn short_tail_cache_expires_at_the_core_retention_edge() {
    use super::super::state::RowAddress;
    use super::super::why::DealChip;
    use std::sync::Arc;
    let mut state = replayable_state(1);
    let row = &mut state.data.data_mut().unwrap().rows[0];
    row.deal.coin = "XALPHA".into();
    row.address = Some(Arc::new(RowAddress {
        core_uid: 1,
        venue: None,
        exchange_key: "EX-XX".into(),
        market: "XALPHA".into(),
        btc_market: None,
        tick_value: moon_core::market::trade_replay::venue_caps::TickValue::Base,
    }));
    row.held = Some((30_000, 30_000));
    let edge = row.deal.close_ms + 30_000 + 48 * 3_600_000;
    state.only_fit = true;
    assert_eq!(
        super::counts_at(&mut state, 60, edge).get(DealChip::ShortTail),
        1
    );
    assert!(order_for(&mut state, 60, edge).is_empty());
    assert_eq!(
        super::counts_at(&mut state, 60, edge + 1).get(DealChip::AcceptedShortTail),
        1
    );
    assert_eq!(order_for(&mut state, 60, edge + 1), [0]);
}

/// Grouping by reason must keep the fit sample first and preserve chronological ties.
#[test]
fn reason_sort_groups_the_sample_first_then_exclusion_buckets() {
    use super::super::columns::COL_WHY;
    let mut state = chip_state();
    state.sort = Some((COL_WHY.to_string(), false));
    assert_eq!(order_for(&mut state, 60, 0), [0, 1, 7, 2, 3, 4, 5, 6]);
    state.sort = Some((COL_WHY.to_string(), true));
    assert_eq!(order_for(&mut state, 60, 0), [5, 6, 4, 3, 2, 1, 7, 0]);
}

/// A stale order must not survive either filter control or a changed tail floor.
#[test]
fn chip_order_cache_reuses_and_invalidates_all_classification_inputs() {
    use super::super::why::DealChip;
    let mut state = chip_state();
    let ptr = order_for(&mut state, 60, 0).as_ptr();
    assert_eq!(order_for(&mut state, 60, 100).as_ptr(), ptr);
    state.chip = Some(DealChip::Fit);
    assert_eq!(order_for(&mut state, 60, 100), [0]);
    assert_eq!(state.order.as_ref().unwrap().chip, Some(DealChip::Fit));
    assert!(order_for(&mut state, 120, 100).is_empty());
    assert_eq!(state.order.as_ref().unwrap().min_tail_s, 120);
    state.data.data_mut().unwrap().rows[0].held = Some((60_000, 180_000));
    state.rows_rev += 1;
    assert_eq!(order_for(&mut state, 120, 100), [0]);
}

/// Footer buckets partition the entire population, with tape presence as an overlapping filter.
#[test]
fn chip_filters_counts_and_sample_switch_agree_on_retained_tape() {
    use super::super::why::DealChip;
    let mut state = chip_state();
    state.sort = None;
    for (chip, expected) in [
        (DealChip::WithTape, vec![0, 2, 3, 4, 5, 6]),
        (DealChip::NoTape, vec![1, 7]),
        (DealChip::Fit, vec![0]),
        (DealChip::ShortTail, vec![2]),
        (DealChip::Hole, vec![3]),
        (DealChip::ModelMiss, vec![4]),
        (DealChip::Unjudged, vec![5, 6]),
    ] {
        state.chip = Some(chip);
        assert_eq!(order_for(&mut state, 60, 0), expected);
        let counts = super::counts_at(&mut state, 60, 0);
        assert_eq!(counts.get(chip), expected.len());
    }
    let counts = super::counts_at(&mut state, 60, 0);
    assert_eq!(counts.counts[1..].iter().sum::<usize>(), 8);
    state.chip = None;
    state.only_fit = true;
    assert_eq!(
        order_for(&mut state, 60, 0),
        [0],
        "lost tape is not a searchable row"
    );
    state.chip = Some(DealChip::Unjudged);
    assert!(
        order_for(&mut state, 60, 0).is_empty(),
        "filters are conjunctive"
    );
}

/// Counts stay cached on unrelated changes, and rebuild on row publication or tail-floor edits.
#[test]
fn chip_counts_recount_only_for_population_or_floor_changes() {
    use super::super::why::DealChip;
    let mut state = chip_state();
    let counts = super::counts_at(&mut state, 60, 0);
    state.chip = Some(DealChip::Hole);
    state.only_fit = true;
    // Bypass publication deliberately: a cache hit must not even inspect changed row contents.
    state.data.data_mut().unwrap().rows[0].ticks = None;
    assert_eq!(super::counts_at(&mut state, 60, 100), counts);
    state.data.data_mut().unwrap().rows[0].ticks = Some(tape_of(3));
    let longer = super::counts_at(&mut state, 120, 100);
    assert_eq!(longer.get(DealChip::ShortTail), 4);
    assert_eq!(longer.get(DealChip::Fit), 0);
    state.data.data_mut().unwrap().rows[0].held = Some((60_000, 180_000));
    state.rows_rev += 1;
    assert_eq!(super::counts_at(&mut state, 120, 100).get(DealChip::Fit), 1);
}

#[test]
fn the_sample_switch_keeps_the_covered_rows_the_model_reproduced() {
    // Row 2: covered, both groups hit, and retained tape. Row 1: no tape. Row 3: refused.
    let mut state = state();
    state.data.data_mut().unwrap().rows[1].ticks = Some(tape_of(3));
    assert!(
        !TicksState::default().only_fit,
        "off by default: the rows without tape are what the fetch button is for"
    );
    state.only_fit = true;
    assert_eq!(uids(&mut state), [2]);
    // A kind without an entry model answers the entry with nothing: the exit's ✓ is enough.
    state.data.data_mut().unwrap().rows[1].verdict = Some(verdict(None, Some(true)));
    state.rows_rev += 1;
    assert_eq!(uids(&mut state), [2]);
    // A covered row the model does not reproduce is out of the sample (the developer's call,
    // 2026-09-23): what the model answers for a variant of it is not an answer. The table
    // still shows it with the switch off, with its verdict in the "model" column.
    for missed in [
        verdict(Some(false), Some(true)),
        verdict(Some(true), Some(false)),
        verdict(Some(true), None),
    ] {
        state.data.data_mut().unwrap().rows[1].verdict = Some(missed);
        state.rows_rev += 1;
        assert!(uids(&mut state).is_empty(), "{missed:?}");
    }
    // A covered row the model has not run on yet is not in the sample either.
    state.data.data_mut().unwrap().rows[1].verdict = None;
    state.rows_rev += 1;
    assert!(uids(&mut state).is_empty());
    // Flipping the switch alone rebuilds the order: the cache keys on it.
    state.only_fit = false;
    assert_eq!(uids(&mut state), [1, 3, 2]);
}

#[test]
fn a_short_result_is_signed_from_its_own_side() {
    let state = state();
    let rows = &state.data.data().unwrap().rows;
    assert!((result_pct(&rows[0]) - 1.0).abs() < 1e-9);
    assert!((result_pct(&rows[1]) + 1.0).abs() < 1e-9);
    assert!(
        (result_pct(&rows[2]) - 1.0).abs() < 1e-9,
        "a short sold lower won"
    );
    let mut state = state;
    state.sort = Some((COL_RESULT.to_string(), true));
    let top = uids(&mut state)[0];
    assert!(top == 1 || top == 3);
}

/// The profit column sorts by the row's money, whatever the prices say.
#[test]
fn profit_sorts_by_the_rows_money() {
    let mut state = state();
    state.sort = Some((COL_PROFIT.to_string(), true));
    assert_eq!(uids(&mut state), [2, 3, 1]);
    state.sort = Some((COL_PROFIT.to_string(), false));
    assert_eq!(uids(&mut state), [1, 3, 2]);
}

/// The held column sorts by each deal's held exit trail; a row with nothing held sorts first.
#[test]
fn the_held_tape_sorts_by_its_trail() {
    let mut state = state();
    state.sort = Some((COL_HELD.to_string(), true));
    assert_eq!(uids(&mut state), [2, 1, 3]);
    state.sort = Some((COL_HELD.to_string(), false));
    assert_eq!(uids(&mut state), [3, 1, 2]);
}

#[test]
fn tape_and_model_sort_by_rank_and_the_cache_follows_the_sort() {
    let mut state = state();
    state.sort = Some((COL_TAPE.to_string(), false));
    assert_eq!(uids(&mut state)[0], 2, "covered first");
    state.sort = Some((COL_MODEL.to_string(), false));
    assert_eq!(uids(&mut state)[0], 2, "both hits first");
    assert_eq!(uids(&mut state)[2], 1, "unanswered last");
    // The cache is keyed by rows_rev and sort: an unchanged pair reuses it.
    let before = state.order.as_ref().map(|c| c.order.clone());
    let again: Vec<usize> = order_for(&mut state, super::super::tail::effective_s(), 0).to_vec();
    assert_eq!(before.as_deref(), Some(again.as_slice()));
}

#[test]
fn covered_and_fetchable_count_what_the_captions_say() {
    let state = state();
    let data = state.data.data().unwrap();
    assert_eq!(data.covered(), 1);
    assert_eq!(data.fetchable().count(), 0, "no address, nothing to ask");
    assert!(data.kinds.is_empty() && !data.entry_modelled());
}

// ---- the variant edits and the search gate ----------------------------------------------------

#[test]
fn variant_edits_fold_to_sorted_changes_and_empty_cells_clear() {
    let mut state = TicksState::default();
    assert!(!state.has_changes());
    state.set_variant("SellPrice", " 0.5 ".into());
    state.set_variant("MShotPrice", "2".into());
    assert_eq!(
        state.variant_changes(),
        vec![
            ("MShotPrice".to_string(), "2".to_string()),
            ("SellPrice".to_string(), "0.5".to_string()),
        ]
    );
    assert!(state.has_changes());
    state.set_variant("MShotPrice", "   ".into());
    assert_eq!(state.variant_changes().len(), 1, "a blank clears the cell");
}

#[test]
fn a_verdict_counts_while_fetching_and_after_a_refused_tail() {
    use moon_core::db::tuner::ticks::params::ParamGroup;
    let mut s = state();
    let data = s.data.data_mut().unwrap();
    data.rows[0].tape = TapeStatus::Covered; // No verdict yet.
    for tape in [
        TapeStatus::Fetching,
        TapeStatus::Refused(TickStatus::NoRoute),
        TapeStatus::Covered,
    ] {
        data.rows[2].tape = tape;
        data.refresh_summary();
        assert_eq!(data.accuracy.n(), 3);
        assert_eq!(data.share_of(ParamGroup::Entry), (1, 3));
        assert_eq!(data.share_of(ParamGroup::Exit), (1, 3));
    }
}

#[test]
fn the_share_gate_answers_per_group_and_only_once_something_answered() {
    use moon_core::db::tuner::ticks::params::ParamGroup;
    let mut data = TicksData::default();
    assert_eq!(data.group_passes(ParamGroup::Entry, 0.8), None);
    data.accuracy.entry.hits = 8;
    data.accuracy.entry.misses = 2;
    data.accuracy.exit.hits = 7;
    data.accuracy.exit.misses = 3;
    assert_eq!(data.group_passes(ParamGroup::Entry, 0.8), Some(true));
    assert_eq!(data.group_passes(ParamGroup::Exit, 0.8), Some(false));
    // The gate is the search settings' own: lowered, the exit group passes too.
    assert_eq!(data.group_passes(ParamGroup::Exit, 0.7), Some(true));
    // The warning, whatever the search makes of it: the exit under the gate, even with nothing
    // reproduced — the worst case; the entry of a scope without an entry model never.
    assert_eq!(data.under_gate(ParamGroup::Exit, 0.8), Some((7, 10)));
    assert_eq!(
        data.under_gate(ParamGroup::Exit, 0.7),
        None,
        "over the gate: no warning"
    );
    assert_eq!(
        data.under_gate(ParamGroup::Entry, 0.9),
        None,
        "no kind, no entry model: no warning"
    );
    data.accuracy.exit.hits = 0;
    data.accuracy.exit.misses = 10;
    assert_eq!(data.under_gate(ParamGroup::Exit, 0.8), Some((0, 10)));
    data.kinds = vec!["MoonShot".into()];
    assert_eq!(data.single_kind(), Some("MoonShot"));
    data.kinds.push("Spread".into());
    assert_eq!(data.single_kind(), None);
}

/// A group is searched when its kinds have a model of it and a trade is fit for the search —
/// under the share gate or not: the gate only warns.
#[test]
fn a_group_is_searched_with_a_model_and_a_fit_trade_whatever_its_share() {
    use moon_core::db::tuner::ticks::params::ParamGroup;
    let mut st = state();
    let data = st.data.data_mut().unwrap();
    // Row 2 is covered, reproduced on both sides and holds enough tape past its close.
    assert_eq!(data.fit(), 1);
    data.accuracy.entry.hits = 1;
    data.accuracy.entry.misses = 9;
    data.accuracy.exit.hits = 1;
    data.accuracy.exit.misses = 9;
    assert!(
        data.group_searchable(ParamGroup::Exit, data.fit()),
        "under the gate, searched"
    );
    assert!(
        !data.group_searchable(ParamGroup::Entry, data.fit()),
        "no kind, no entry model"
    );
    data.kinds = vec!["MoonShot".into()];
    assert!(data.group_searchable(ParamGroup::Entry, data.fit()));
    // No fit trade — the exit missed on the only covered one — and neither group has anything
    // to learn on, the entry included: a fit trade needs its exit reproduced as well.
    data.rows[1].verdict = Some(verdict(Some(true), Some(false)));
    assert_eq!(data.fit(), 0);
    assert!(!data.group_searchable(ParamGroup::Exit, data.fit()));
    assert!(!data.group_searchable(ParamGroup::Entry, data.fit()));
}

#[test]
fn invalidate_stops_the_search_and_drops_the_variant_scores_but_keeps_the_edits() {
    let mut state = state();
    state.set_variant("SellPrice", "1".into());
    state.var_stats = Some(moon_core::db::tuner::VarStats::default());
    let handle = moon_core::db::tuner::threshold_search::SearchHandle::new();
    state.sugg = super::super::state::SuggState::Running {
        handle: handle.clone(),
        total: 3,
        parallel: 1,
        started: std::time::Instant::now(),
        estimate: None,
        sample: (23, 9),
        stopping: false,
        planned: 0.0,
        shown: std::cell::Cell::new(0),
    };
    state.last_result = Some(moon_core::db::tuner::ticks::SearchResult {
        values: Vec::new(),
        searched: Vec::new(),
        train: Default::default(),
        holdout: Some(Default::default()),
        holdout_open: 0,
        holdout_open_profit: 0.0,
        fact_train: Default::default(),
        base_train: None,
        purged: 0,
        fact_holdout: None,
        base_holdout: None,
        holdout_loses: false,
        seed: 1,
        stats: Default::default(),
    });
    state.invalidate();
    assert!(handle.is_cancelled());
    assert!(matches!(state.sugg, super::super::state::SuggState::Idle));
    assert!(state.var_stats.is_none());
    assert!(
        state.last_result.is_none(),
        "the last search's holdout is of the previous scope's deals"
    );
    assert!(
        state.has_changes(),
        "the user's edits survive a scope change"
    );
}

/// The gate reads the typed per cent, falls back to the default on anything else, and never
/// goes past the whole.
#[test]
fn the_gate_reads_the_typed_percent() {
    let mut state = TicksState::default();
    assert_eq!(
        state.gate(),
        f64::from(super::super::state::DEFAULT_GATE_PCT) / 100.0
    );
    state.gate_pct = "65".into();
    assert_eq!(state.gate(), 0.65);
    state.gate_pct = "250".into();
    assert_eq!(state.gate(), 1.0);
    state.gate_pct = "abc".into();
    assert_eq!(state.gate(), 0.8);
}

/// What the layout keeps of the axis comes back as it went out.
#[test]
fn the_axis_settings_restore_what_they_saved() {
    let mut state = TicksState::default();
    state.iters = "40".into();
    state.seed = "123".into();
    state.passes = "8".into();
    state.gate_pct = "70".into();
    state.train_pct = 80;
    state.locked.insert("SellPrice".into());
    let saved = state.saved();
    let mut back = TicksState::default();
    back.restore(&saved);
    assert_eq!(back.iters, "40");
    assert_eq!(back.seed, "123");
    assert_eq!(back.passes, "8");
    assert_eq!(back.gate_pct, "70");
    assert_eq!(back.train_pct, 80);
    assert!(back.locked.contains("SellPrice"));
    // A seed that is not a number is not kept.
    state.seed = "x1".into();
    assert_eq!(state.saved().seed, None);
}

/// A fresh window restores row and group ticks independently of the single-field choice.
#[test]
fn parameter_selection_survives_restart_and_scope_changes() {
    let mut state = TicksState::default();
    state.set_checked(&["UseStopLoss", "StopLoss", "UseTrailing"], false);
    state.set_checked(&["StopLoss"], true);
    state.selected_field = Some("UseTrailing".into());
    let saved = state.saved();
    assert_eq!(saved.locked, ["UseStopLoss", "UseTrailing"]);

    let mut back = TicksState::default();
    back.restore(&saved);
    assert_eq!(back.locked, state.locked);
    assert_eq!(back.active_field(), None);
    let scope = |key| {
        let knob = moon_core::db::tuner::ticks::TICK_PARAMS
            .iter()
            .find(|knob| knob.key == key)
            .unwrap();
        TicksData {
            grid: super::super::sections::layout(
                &moon_core::db::tuner::ticks::params::ParamSection::GRID_ORDER,
                &[],
                &[knob],
                &Default::default(),
            )
            .into(),
            ..Default::default()
        }
    };
    back.data.apply(Ok(scope("StopLoss")));
    assert_eq!(back.active_field(), None);
    back.set_checked(&["StopLoss"], false);
    back.data.apply(Ok(scope("UseTrailing")));
    assert_eq!(back.active_field(), Some("UseTrailing"));
    assert!(back.locked.contains("UseTrailing"));
    back.set_checked(&["StopLoss", "UseTrailing", "UseStopLoss"], true);
    assert!(back.saved().locked.is_empty());
}

/// A reload carries what the last load judged only for the same trade with the same stamps and
/// prices; a row rewritten under its uid is judged again.
#[test]
fn a_reload_carries_only_the_trade_it_judged() {
    let before = deal(7, 1_000, 100.0, 101.0, false);
    assert!(super::super::load::carryable(&before, &before));
    let mut moved = before.clone();
    moved.close_ms += 1;
    assert!(!super::super::load::carryable(&before, &moved));
    let mut repriced = before.clone();
    repriced.sell_price = 101.5;
    assert!(!super::super::load::carryable(&before, &repriced));
    let other = deal(8, 1_000, 100.0, 101.0, false);
    assert!(!super::super::load::carryable(&before, &other));
}

/// Report ids are local to a core. The answer for the first row must not fall on the last row
/// with the same id, even when both were missing and the replay finishes out of order.
#[test]
fn replay_keeps_equal_report_ids_on_separate_cores() {
    let mut state = state();
    let data = state.data.data_mut().unwrap();
    let first = data.rows[0].clone();
    let mut second = first.clone();
    second.deal.core_uid = 2;
    second.deal.coin = "XBETA".into();
    data.rows = vec![first.clone(), second.clone()].into();
    data.rebuild_row_index();
    let mut answer = first;
    answer.tape = TapeStatus::Covered;
    answer.held = Some((10_000, 70_000));
    state.update_rows(vec![answer], false);
    let rows = &state.data.data().unwrap().rows;
    assert_eq!(rows[0].tape, TapeStatus::Covered);
    assert_eq!(rows[0].held, Some((10_000, 70_000)));
    assert_eq!(rows[1].tape, TapeStatus::Missing);
    assert_eq!(rows[1].held, second.held);
    second.tape = TapeStatus::Refused(TickStatus::NoRoute);
    state.update_rows(vec![second], false);
    let rows = &state.data.data().unwrap().rows;
    assert_eq!(rows[1].tape, TapeStatus::Refused(TickStatus::NoRoute));
    assert_eq!(rows[0].tape, TapeStatus::Covered);
}

/// The fetch job's words on a hop land in order and in one pass: a mark, then that row's
/// answer, leaves the answer; a stop unmarks only what is still fetching; a row not in the
/// table is skipped.
#[test]
fn the_fetch_edits_land_in_order_in_one_pass() {
    use super::super::state::RowEdit;
    use moon_core::db::tuner::ticks::DealId::ReportUid;
    let mut state = state();
    let answer = DealRow {
        deal: deal(1, 3_000, 100.0, 101.0, false),
        tape: TapeStatus::Covered,
        verdict: Some(verdict(Some(true), Some(true))),
        address: None,
        ticks: None,
        entry_line: None,
        held: Some((60_000, 60_000)),
    };
    assert!(state.edit_rows([
        ((1, ReportUid(1)), RowEdit::MarkFetching),
        ((1, ReportUid(1)), RowEdit::Replay(Box::new(answer), None)),
        ((1, ReportUid(2)), RowEdit::UnmarkFetching),
        ((1, ReportUid(99)), RowEdit::MarkFetching),
    ]));
    let data = state.data.data().expect("data");
    let row = |uid: i64| {
        data.rows
            .iter()
            .find(|r| r.deal.report_uid == uid)
            .expect("row")
    };
    assert_eq!(row(1).tape, TapeStatus::Covered);
    assert!(row(1).verdict.is_some());
    // Covered, not fetching: the unmark leaves it alone.
    assert_eq!(row(2).tape, TapeStatus::Covered);
    // The answer was counted: both judged rows are fit now.
    assert_eq!(data.fit(), 2);
}

/// A packed tape of `n` prints, one a millisecond.
fn tape_of(n: usize) -> super::super::tape::PackedTape {
    super::super::tape::PackedTape::pack(
        (0..n)
            .map(|i| moon_core::feed::types::Tick {
                time_ms: 1_000.0 + i as f64,
                price: 1.0,
                qty: 1.0,
                side: moon_core::feed::types::Side::Buy,
            })
            .collect(),
    )
}

/// Only a fit row is ever replayed: a tape on any other row is let go, and what stays is
/// counted in bytes, packed.
#[test]
fn the_cap_keeps_only_the_fit_rows_tapes_and_counts_them_packed() {
    let mut data = TicksData {
        rows: vec![
            DealRow {
                deal: deal(1, 1_000, 100.0, 101.0, false),
                tape: TapeStatus::Covered,
                verdict: Some(verdict(Some(true), Some(true))),
                address: None,
                ticks: Some(tape_of(10)),
                entry_line: None,
                held: Some((60_000, 60_000)),
            },
            DealRow {
                deal: deal(2, 2_000, 100.0, 99.0, false),
                tape: TapeStatus::Covered,
                verdict: Some(verdict(Some(false), Some(false))),
                address: None,
                ticks: Some(tape_of(10)),
                entry_line: None,
                held: None,
            },
        ]
        .into(),
        ..TicksData::default()
    };
    assert!(
        data.rows[0].fit_with(&Admission::current())
            && !data.rows[1].fit_with(&Admission::current())
    );
    data.retain_within_cap();
    assert!(data.rows[0].ticks.is_some());
    assert!(
        data.rows[1].ticks.is_none(),
        "an unfit row's tape is never replayed"
    );
    let budget = data.tape_budget();
    assert_eq!(
        (budget.rows, budget.fit, budget.replayable, budget.dropped),
        (2, 1, 1, 0)
    );
    assert_eq!((budget.prints, budget.bytes), (10, 120));
}

/// A fit row the cap left tapeless is what a scope reload must read again; a row that holds
/// its tape, or one that is not fit, is carried as it is.
#[test]
fn a_fit_row_without_its_tape_is_the_one_that_lost_it() {
    let mut row = DealRow {
        deal: deal(1, 1_000, 100.0, 101.0, false),
        tape: TapeStatus::Covered,
        verdict: Some(verdict(Some(true), Some(true))),
        address: None,
        ticks: Some(tape_of(3)),
        entry_line: None,
        held: Some((60_000, 60_000)),
    };
    let admission = super::super::tail::Admission::current();
    assert!(!row.lost_tape(&admission));
    row.ticks = None;
    assert!(row.lost_tape(&admission));
    row.verdict = Some(verdict(Some(false), Some(true)));
    assert!(
        !row.lost_tape(&admission),
        "an unfit row keeps no tape by design"
    );
}

/// A reproduced row whose tape stops short of the shortest tail past the close is out of the
/// sample: nothing held past the close against the setting in force, whatever the store's
/// margin caps it at, while two hours reach any of them.
#[test]
fn a_reproduced_row_with_a_short_tail_is_not_fit() {
    let mut row = DealRow {
        deal: deal(1, 1_000, 100.0, 101.0, false),
        tape: TapeStatus::Covered,
        verdict: Some(verdict(Some(true), Some(true))),
        address: None,
        ticks: Some(tape_of(3)),
        entry_line: None,
        held: Some((60_000, 0)),
    };
    assert!(!row.fit_with(&Admission::current()));
    row.held = Some((60_000, 7_200_000));
    assert!(row.fit_with(&Admission::current()));
}

/// A reproduced row with a hole in its tape is out of the sample: a variant reaching into the
/// hole ends there unanswered, and the search refuses every point that leaves a deal so.
#[test]
fn a_reproduced_row_with_a_hole_in_its_tape_is_not_fit() {
    let mut row = DealRow {
        deal: deal(1, 1_000, 100.0, 101.0, false),
        tape: TapeStatus::Covered,
        verdict: Some(verdict(Some(true), Some(true))),
        address: None,
        ticks: Some(tape_of(3)),
        entry_line: None,
        held: Some((60_000, 7_200_000)),
    };
    assert!(row.fit_with(&Admission::current()));
    row.deal.gap = Some(moon_core::db::tuner::ticks::gap::TapeGap {
        from_ms: 1_500,
        to_ms: 2_500,
        fact_line: None,
        fact_stop: None,
    });
    assert!(!row.fit_with(&Admission::current()));
}

/// A percent that rounds to zero must not read `-0.00`. The sign the colour uses is the same
/// rounded value, so the cell cannot be red and unsigned at once.
#[test]
fn a_percent_that_rounds_to_zero_is_unsigned() {
    use moon_core::util::fmt::DeltaSign;
    let (text, sign) = paint_fixed(-0.004, 2);
    assert_eq!(text, "0.00");
    assert_eq!(sign, DeltaSign::Zero);
    let (text, sign) = paint_fixed(-3.414, 2);
    assert_eq!(text, "-3.41");
    assert_eq!(sign, DeltaSign::Negative);
    let (text, sign) = paint_fixed(1.2, 2);
    assert_eq!(text, "+1.20");
    assert_eq!(sign, DeltaSign::Positive);
}

/// `n` fit rows whose tape is in memory — the set the search and the variant column replay.
fn replayable_state(n: usize) -> TicksState {
    let rows: Vec<_> = (0..n)
        .map(|i| DealRow {
            deal: deal(i as i64 + 1, 1_000 * (i as i64 + 1), 100.0, 101.0, false),
            tape: TapeStatus::Covered,
            verdict: Some(verdict(Some(true), Some(true))),
            address: None,
            ticks: Some(tape_of(3)),
            entry_line: None,
            held: Some((60_000, 600_000)),
        })
        .collect();
    let mut state = TicksState::default();
    state.data.apply(Ok(TicksData {
        rows: rows.into(),
        ..TicksData::default()
    }));
    state
}

/// Under the floor the search buttons are off, with the count the line and tooltips name; at
/// the floor they are on.
#[test]
fn the_search_is_off_under_the_deal_floor() {
    use moon_core::db::tuner::ticks::search::MIN_SEARCH_DEALS;
    assert_eq!(
        replayable_state(MIN_SEARCH_DEALS - 1).search_too_few(),
        Some(MIN_SEARCH_DEALS - 1)
    );
    assert_eq!(replayable_state(MIN_SEARCH_DEALS).search_too_few(), None);
    assert_eq!(
        TicksState::default().search_too_few(),
        None,
        "nothing loaded is not a refusal"
    );
}

/// A current search result cannot recommend Apply after its displayed score falls below the floor.
#[test]
fn a_variant_scored_on_too_few_deals_does_not_light_save() {
    use moon_core::db::tuner::ticks::search::MIN_SEARCH_DEALS;
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::default();
    state.set_variant("StopLoss", "-0.5".into());
    use super::super::summary::{SummaryModel, Verdict};
    let tally = |n, profit| {
        let mut tally = moon_core::db::metrics::Tally::default();
        tally.n = n;
        tally.profit = profit;
        tally
    };
    state.result_variant = state.variant_changes();
    state.last_result = Some(moon_core::db::tuner::ticks::SearchResult {
        values: Vec::new(),
        searched: Vec::new(),
        train: tally(23, 17.0),
        fact_train: tally(23, 11.0),
        base_train: Some(tally(23, 12.0)),
        purged: 0,
        holdout: Some(tally(9, 8.0)),
        fact_holdout: Some(tally(9, 3.0)),
        base_holdout: Some(tally(9, 4.0)),
        holdout_open: 0,
        holdout_open_profit: 0.0,
        holdout_loses: false,
        seed: 43,
        stats: Default::default(),
    });
    state.var_stats = Some(moon_core::db::tuner::VarStats::default());
    state.var_n = 4;
    assert_eq!(state.variant_too_few(), Some(4));
    assert!(state.has_changes());
    let model = SummaryModel::from_state(&state, String::new(), false);
    assert_ne!(model.verdict, Verdict::Apply);
    assert!(model.warnings.contains(
        &rust_i18n::t!("analytics.ticks.var_too_few", n = 4, min = MIN_SEARCH_DEALS).to_string()
    ));
    state.var_n = MIN_SEARCH_DEALS;
    assert_eq!(state.variant_too_few(), None);
    assert_eq!(
        SummaryModel::from_state(&state, String::new(), false).verdict,
        Verdict::Apply,
        "the sufficient current result gains on both independently checked slices"
    );
}

/// A heavy user's table: 10 cores, several strategies, `n` deals, most covered with live deltas.
fn heavy_rows(n: usize) -> Vec<DealRow> {
    use super::super::state::RowAddress;
    use moon_core::db::tuner::ticks::deltas::{Bar, DeltaTrack, LOOKBACK_MS, TrackInputs};
    use std::sync::Arc;
    let t0: i64 = 1_790_000_000_000;
    let bars = |price: f64| -> Vec<Bar> {
        (t0 - LOOKBACK_MS - 600_000..t0)
            .step_by(60_000)
            .enumerate()
            .map(|(i, from)| {
                let p = price + (i % 17) as f64 * 0.3;
                Bar {
                    from_ms: from,
                    to_ms: from + 60_000,
                    open: p,
                    high: p * 1.01,
                    low: p * 0.99,
                    close: p,
                }
            })
            .collect()
    };
    let tracks: Vec<Arc<DeltaTrack>> = (0..64)
        .filter_map(|i| {
            let coin = bars(100.0 + i as f64);
            let btc = bars(50_000.0 + i as f64 * 10.0);
            let snapshot = Deltas {
                btc1m: 0.1 * i as f64,
                d1m: 0.05 * i as f64,
                ..Deltas::default()
            };
            DeltaTrack::build(TrackInputs {
                coin_bars: &coin,
                ticks: &[],
                covered: &[(t0, t0 + 60_000)],
                btc_bars: &btc,
                eval: (t0, t0 + 60_000),
                anchor: Some((t0, &snapshot)),
            })
            .map(Arc::new)
        })
        .collect();
    assert!(!tracks.is_empty(), "synthetic tracks build");
    let addresses: Vec<Arc<RowAddress>> = (0..10u64)
        .map(|core| {
            Arc::new(RowAddress {
                core_uid: core,
                venue: Some(moon_core::venue::venue(4).expect("futures venue")),
                exchange_key: "EX-XX".into(),
                market: "XALPHAUSDT".into(),
                btc_market: None,
                tick_value: moon_core::market::trade_replay::venue_caps::TickValue::Base,
            })
        })
        .collect();
    let now = jiff::Timestamp::now().as_millisecond();
    (0..n)
        .map(|i| {
            let mut d = deal(
                i as i64,
                now - 86_400_000 + i as i64,
                100.0,
                101.0,
                i % 3 == 0,
            );
            d.core_uid = (i % 10) as u64;
            d.strategy_id = (i % 7) as i64;
            d.core_name = "CORE_A".into();
            d.coin = "XALPHA".into();
            let covered = i % 5 != 0;
            if covered {
                d.delta_track = Some(tracks[i % tracks.len()].clone());
            }
            DealRow {
                deal: d,
                tape: if covered {
                    TapeStatus::Covered
                } else {
                    TapeStatus::Missing
                },
                verdict: covered.then(|| verdict(Some(i % 4 != 0), Some(i % 6 != 0))),
                address: Some(addresses[i % 10].clone()),
                ticks: None,
                entry_line: None,
                held: covered.then_some((30_000, if i % 9 == 0 { 5_000 } else { 120_000 })),
            }
        })
        .collect()
}

/// Mean time of `f` over `iters` runs, in ms.
fn time_ms(iters: u32, mut f: impl FnMut()) -> f64 {
    let start = std::time::Instant::now();
    for _ in 0..iters {
        f();
    }
    start.elapsed().as_secs_f64() * 1_000.0 / f64::from(iters)
}

/// A fetch edit during a background reload must not copy the entire held publication on the UI.
#[test]
#[ignore = "scale probe: run by hand with --ignored --nocapture"]
fn scale_probe_snapshot_updates() {
    for n in [20_000, 100_000] {
        let mut state = TicksState::default();
        state.data.apply(Ok(TicksData {
            rows: heavy_rows(n).into(),
            ..Default::default()
        }));
        let copy_on_write = time_ms(5, || {
            let before = state.data.data().cloned().unwrap();
            state.data.data_mut().unwrap().rows[0].tape = TapeStatus::Covered;
            assert_eq!(before.rows[0].tape, TapeStatus::Missing);
            assert_eq!(state.data.data().unwrap().rows[0].tape, TapeStatus::Covered);
            drop(before);
            state.data.data_mut().unwrap().rows[0].tape = TapeStatus::Missing;
        });
        println!("[probe] n={n} snapshot_held_row_edit={copy_on_write:.3}ms");
    }
}

/// Empty listener hops must not rebuild an index or summaries over the whole deal table.
#[test]
#[ignore = "scale probe: run by hand with --ignored --nocapture"]
fn scale_probe_empty_fetch_hops_100k() {
    let mut state = TicksState::default();
    state.data.apply(Ok(TicksData {
        rows: heavy_rows(100_000).into(),
        ..Default::default()
    }));
    let revision = state.rows_rev;
    let mut samples = Vec::new();
    for _ in 0..7 {
        let started = std::time::Instant::now();
        state.edit_rows(std::iter::empty());
        samples.push(started.elapsed().as_secs_f64() * 1_000.0);
        assert_eq!(state.rows_rev, revision);
    }
    samples.sort_by(f64::total_cmp);
    println!("[probe] tape_empty_hop=100000 median={:.6}ms", samples[3]);
}

/// Compaction must retain every kind/strategy/core combination and the grid's full row layout.
#[test]
fn compact_grid_scope_preserves_kinds_pairs_and_grid_rows() {
    use super::super::sections::{grid_deals, grid_for};
    let first = deal(1, 1_000, 1.0, 1.01, false);
    let mut second_kind = first.clone();
    second_kind.kind = "Spread".into();
    let mut second_strategy = first.clone();
    second_strategy.strategy_id += 1;
    let mut second_core = first.clone();
    second_core.core_uid += 1;
    let deals = vec![
        first.clone(),
        first,
        second_kind,
        second_strategy,
        second_core,
    ];
    let compact = grid_deals(&deals);
    let identities = |deals: &[Deal]| {
        deals
            .iter()
            .map(|deal| (deal.strategy_id, deal.core_uid, deal.kind.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(identities(&compact), identities(&deals[1..]));
    let store = moon_core::session::CoreStore::default();
    let deps = moon_core::feed::strategy_deps::FieldDeps::bundled();
    assert_eq!(
        grid_for(&store, &deals, std::iter::empty(), &deps),
        grid_for(&store, &compact, std::iter::empty(), &deps)
    );
}

/// Scale probe of the render-time passes over the deal table: `cargo test --release` is not
/// what ships, so read the numbers on the debug build the user runs.
#[test]
#[ignore = "scale probe: run by hand with --ignored --nocapture"]
fn scale_probe_ticks_render_passes() {
    let _locale = crate::test_locale::force("en");
    for n in [20_000usize, 100_000] {
        let data = TicksData {
            rows: heavy_rows(n).into(),
            kinds: vec!["MoonShot".into()],
            ..Default::default()
        };
        let kpi = time_ms(10, || {
            std::hint::black_box((
                data.fit(),
                data.covered(),
                data.replayable().count(),
                data.entry_modelled(),
            ));
        });
        let readiness = time_ms(10, || {
            std::hint::black_box(data.readiness(
                jiff::Timestamp::now().as_millisecond(),
                super::super::tail::effective_s(),
            ));
        });
        let deltas = time_ms(10, || {
            std::hint::black_box(super::super::delta_summary::delta_summary(&data.rows));
        });
        let clone = time_ms(10, || {
            let judged: std::collections::HashMap<DealKey, DealRow> = data
                .rows
                .iter()
                .filter(|r| matches!(r.tape, TapeStatus::Covered | TapeStatus::Refused(_)))
                .map(|r| (r.deal.key(), r.clone()))
                .collect();
            std::hint::black_box(judged);
        });
        let deals: Vec<_> = data.rows.iter().map(|r| r.deal.clone()).collect();
        let reload_key = super::super::signature::ReloadKey {
            scope: 0,
            period: (0, 1),
            model: Default::default(),
            sample: super::super::signature::SamplePolicy::current(),
            refusal_revision: 0,
            tape_rev: 0,
            addresses: 0,
        };
        let skip = time_ms(10, || {
            assert!(std::hint::black_box(super::super::signature::can_skip(
                Some(&reload_key),
                &reload_key,
                &data.rows,
                0,
                i64::MAX,
                |_| true,
            )));
        });
        println!("[probe] n={n} unchanged_reload_scan={skip:.3}ms");
        let compact = super::super::sections::grid_deals(&deals);
        let compact_grid = time_ms(100, || {
            std::hint::black_box(super::super::sections::grid_for(
                &moon_core::session::CoreStore::default(),
                &compact,
                std::iter::empty(),
                &moon_core::feed::strategy_deps::FieldDeps::bundled(),
            ));
        });
        let grid = time_ms(10, || {
            std::hint::black_box(super::super::sections::grid_for(
                &moon_core::session::CoreStore::default(),
                &deals,
                std::iter::empty(),
                &moon_core::feed::strategy_deps::FieldDeps::bundled(),
            ));
        });
        println!(
            "[probe] n={n} reload_grid={grid:.3}ms compact_grid={compact_grid:.3}ms representatives={}",
            compact.len()
        );
        println!("[probe] n={n} kpi={kpi:.3}ms deltas={deltas:.3}ms judged_clone={clone:.3}ms");
        let mut state = TicksState::default();
        state.data.apply(Ok(data));
        let snapshot = time_ms(1_000, || {
            std::hint::black_box((
                state.data.data().cloned(),
                std::sync::Arc::clone(&state.settled),
            ));
        });
        println!("[probe] n={n} reload_snapshot={snapshot:.6}ms");
        let expected = state.population();
        let expected_delta =
            super::super::delta_summary::delta_summary(&state.data.data().unwrap().rows);
        assert_eq!(
            super::super::delta_summary::cached(&mut state),
            expected_delta
        );
        let cached = time_ms(1_000, || {
            assert_eq!(std::hint::black_box(state.population()), expected);
        });
        let cached_deltas = time_ms(100, || {
            assert_eq!(
                std::hint::black_box(super::super::delta_summary::cached(&mut state)),
                expected_delta
            );
        });
        println!(
            "[probe] n={n} readiness={readiness:.3}ms cached_population={cached:.6}ms cached_deltas={cached_deltas:.6}ms"
        );
    }
}

/// Late walks can arrive after a reload changed the report but kept its number. The old
/// verdict must neither claim the new row nor leave its progress mark stranded.
#[test]
fn a_delayed_fetch_cannot_overwrite_a_corrected_trade() {
    use super::super::state::RowEdit;
    for correction in 0..4 {
        let mut state = state();
        let data = state.data.data_mut().unwrap();
        let mut old = data.rows[0].clone();
        let key = old.deal.key();
        let row = &mut data.rows[0];
        match correction {
            0 => row.deal.close_ms += 10,
            1 => row.deal.is_short = !row.deal.is_short,
            2 => row.deal.buy_price += 1.0,
            _ => data.report_hook_depths = std::sync::Arc::new([(key, 3.0)].into()),
        }
        let held = row.held;
        old.tape = TapeStatus::Covered;
        old.held = Some((99_000, 99_000));
        let snapshot = state.data.data().unwrap().clone();
        let revision = state.rows_rev;
        assert!(!state.edit_rows([(key, RowEdit::Replay(Box::new(old.clone()), None))]));
        assert_eq!(
            state.rows_rev, revision,
            "a rejected answer cannot dirty the sort"
        );
        assert!(std::ptr::eq(
            &snapshot.rows[0],
            &state.data.data().unwrap().rows[0]
        ));
        assert!(!state.edit_rows([
            (key, RowEdit::MarkFetching),
            (key, RowEdit::Replay(Box::new(old), None)),
        ]));
        let actual = &state.data.data().unwrap().rows[0];
        assert_eq!(actual.tape, TapeStatus::Missing);
        assert_eq!(actual.held, held);
    }
}
