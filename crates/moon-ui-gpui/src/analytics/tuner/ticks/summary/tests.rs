//! Synthetic verdict and displayed-change regressions, without user data or a live view.

use std::collections::HashMap;
use std::time::Duration;

use super::super::axis::TicksAxis;
use super::super::state::{NowValue, SearchStop, TicksData, TicksState};
use super::{
    Against, SummaryModel, Unchecked, Verdict, Why, WriteConfirm, is_verdict_pinned, verdict_of,
};
use crate::analytics::tuner::shared::{InlineWrite, SaveAuthority, SaveTarget};
use moon_core::db::metrics::Tally;
use moon_core::db::tuner::ticks::batch_search::{Checks, FieldNeighbours, Gain, Neighbour};
use moon_core::db::tuner::ticks::search::{MIN_HOLDOUT, SearchResult, VariantScore};

/// Publishing stage-B rows must not turn an unanswered tape read into a zero-sample refusal.
#[test]
fn selected_strategy_waits_for_tape_before_refusing_the_sample() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::default();
    state.data.apply(Ok(TicksData::default()));
    state.tape_reading = true;
    state.sugg_refusal = Some("previous refusal".into());
    let loading = SummaryModel::from_state(&state, "fixture".into(), false);
    assert!(loading.loading);
    assert_eq!(loading.verdict, Verdict::Idle);
    state.tape_reading = false;
    let settled = SummaryModel::from_state(&state, "fixture".into(), false);
    assert!(!settled.loading);
    assert!(matches!(settled.verdict, Verdict::Cannot(_)));
}

/// A reload's tape read keeps the card's verdict in place instead of swapping it for a loading
/// face and back — every row under it jumped on each read — and never carries it to another
/// strategy.
#[test]
fn a_tape_read_keeps_the_scopes_last_verdict() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::default();
    state.data.apply(Ok(TicksData::default()));
    state.sugg_refusal = Some("previous refusal".into());
    let settled = SummaryModel::from_state(&state, "fixture".into(), false).verdict;
    assert!(matches!(settled, Verdict::Cannot(_)));
    state.tape_reading = true;
    let reading = SummaryModel::from_state(&state, "fixture".into(), false);
    assert!(reading.loading);
    assert_eq!(reading.verdict, settled, "the same scope keeps its verdict");
    assert_eq!(
        SummaryModel::from_state(&state, "another".into(), false).verdict,
        Verdict::Idle,
        "another scope starts idle"
    );
}

/// An expired startup forecast must not pin hundreds of remaining restarts to one second.
#[test]
fn remaining_time_tracks_observed_progress_after_the_startup_estimate_expires() {
    use super::remaining_time;
    let elapsed = Duration::from_secs(229);
    assert_eq!(
        remaining_time(458, elapsed, Some(Duration::from_secs(120))),
        Some(Duration::from_secs(271))
    );
    assert_eq!(
        remaining_time(0, elapsed, Some(Duration::from_secs(120))),
        None
    );
    assert_eq!(
        remaining_time(0, Duration::from_secs(20), Some(Duration::from_secs(120))),
        Some(Duration::from_secs(100))
    );
    assert_eq!(remaining_time(1000, elapsed, None), None);
}

/// Set synthetic slice figures without reaching the core tally's private cumulative peak.
fn tally(n: i64, profit: f64) -> Tally {
    let mut tally = Tally::default();
    tally.n = n;
    tally.profit = profit;
    tally
}

/// A synthetic result whose gains and sufficient holdout independently support Apply: one moved
/// field, and on both slices the fact below the strategies' own replay below V1 — the model
/// over-estimates this scope by 1.0 a slice, which must not count toward V1.
fn result() -> SearchResult {
    // Summary copy translates; the first lookup must not run on the 2 MiB test stack.
    crate::test_locale::warm();
    SearchResult {
        values: vec![("TakeProfit".into(), "1.5".into())],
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
    }
}

/// Omitting the embargo caption would hide why the chronological training sample shrank.
#[test]
fn summary_states_purged_training_deals() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::default();
    state.last_result = Some(result());
    state.last_result.as_mut().unwrap().purged = 2;
    let model = SummaryModel::from_state(&state, String::new(), false);
    assert_eq!(
        model.train.unwrap().sub,
        "Trades: 23 (2 left out: their tape reaches the held-back period)"
    );
    state.last_result.as_mut().unwrap().purged = 0;
    assert_eq!(
        SummaryModel::from_state(&state, String::new(), false)
            .train
            .unwrap()
            .sub,
        "Trades: 23"
    );
}

/// Sample losses caused by held edits must refuse advice even when both scored slices improve.
#[test]
fn held_open_sample_mismatch_refuses_apply() {
    let mut r = result();
    r.stats.left_open_by_held = 3;
    assert_eq!(
        verdict_of(None, None, None, Some(&r), true),
        Verdict::DontApply(Why::HeldOpen { n: 3 })
    );
}

/// Weakening strict gains, ignoring open trades, or checking holdout before train changes advice.
#[test]
fn verdicts_agree_with_both_slices_and_require_strict_gains() {
    let mut cases = vec![(result(), Verdict::Apply)];
    // Above the fact (11.0) and below the strategies' own replay (12.0): the model's error on
    // the scope is not a gain of V1's.
    let mut train_loss = result();
    train_loss.train.profit = 11.5;
    cases.push((train_loss, Verdict::DontApply(Why::Train(Against::Base))));
    // Likewise on the holdout: above the fact (3.0), below the base (4.0).
    let mut hold_loss = result();
    hold_loss.holdout.as_mut().unwrap().profit = 3.5;
    hold_loss.holdout_loses = true;
    cases.push((
        hold_loss,
        Verdict::DontApply(Why::HoldoutWorse(Against::Base)),
    ));
    let mut open = result();
    open.holdout_open = 2;
    open.holdout_loses = true;
    cases.push((open, Verdict::DontApply(Why::HoldoutOpen { k: 2 })));
    let mut whole = result();
    whole.holdout = None;
    whole.fact_holdout = None;
    cases.push((whole, Verdict::Unchecked(Unchecked::Whole)));
    let mut small = result();
    small.holdout.as_mut().unwrap().n = MIN_HOLDOUT - 1;
    small.holdout_open = 1;
    small.holdout_loses = true;
    cases.push((small, Verdict::Unchecked(Unchecked::Small(MIN_HOLDOUT - 1))));
    let mut train_tie = result();
    train_tie.train.profit = train_tie.base_train.as_ref().unwrap().profit;
    cases.push((train_tie, Verdict::DontApply(Why::NoGain)));
    let mut hold_tie = result();
    hold_tie.holdout.as_mut().unwrap().profit = hold_tie.base_holdout.as_ref().unwrap().profit;
    cases.push((hold_tie, Verdict::DontApply(Why::NoGain)));
    let mut flagged = result();
    flagged.holdout_loses = true;
    cases.push((flagged, Verdict::DontApply(Why::NoGain)));
    for (r, expected) in cases {
        let actual = verdict_of(None, None, None, Some(&r), true);
        assert_eq!(actual, expected);
        if actual == Verdict::Apply {
            assert!(!r.holdout_loses && r.holdout_open == 0);
            assert!(r.train.profit > r.base_train.as_ref().unwrap().profit);
            assert!(r.holdout.as_ref().unwrap().profit > r.base_holdout.as_ref().unwrap().profit);
        }
    }
}

/// Without the strategies' own replay the fact stands in, and it may refuse V1 but never
/// recommend it: the fact carries the model's whole error on the scope. Letting such a result
/// reach Apply is the comparison this card was rebuilt to drop.
#[test]
fn a_missing_base_can_refuse_but_never_recommend() {
    let mut no_base = result();
    no_base.base_train = None;
    no_base.base_holdout = None;
    // Gains on the fact on both slices, a sufficient closed holdout: Apply before, never now.
    assert_eq!(
        verdict_of(None, None, None, Some(&no_base), true),
        Verdict::Unchecked(Unchecked::NoBase)
    );
    let mut whole = no_base.clone();
    whole.holdout = None;
    whole.fact_holdout = None;
    assert_eq!(
        verdict_of(None, None, None, Some(&whole), true),
        Verdict::Unchecked(Unchecked::NoBase),
        "the missing base is the reason to name, not the missing holdout"
    );
    // The base replays the fitted deals but not the held-back ones: still no advice.
    let mut half = result();
    half.base_holdout = None;
    assert_eq!(
        verdict_of(None, None, None, Some(&half), true),
        Verdict::Unchecked(Unchecked::NoBase)
    );
    let mut train_loss = no_base.clone();
    train_loss.train.profit = 7.0;
    assert_eq!(
        verdict_of(None, None, None, Some(&train_loss), true),
        Verdict::DontApply(Why::Train(Against::Fact))
    );
    let mut hold_loss = no_base;
    hold_loss.holdout.as_mut().unwrap().profit = -2.0;
    assert_eq!(
        verdict_of(None, None, None, Some(&hold_loss), true),
        Verdict::DontApply(Why::HoldoutWorse(Against::Fact))
    );
}

/// The card sets the strategies' own replay between the fact and V1, so the model's error on
/// the scope reads on its own line; a slice without one says so instead of repeating the fact.
#[test]
fn profit_rows_carry_the_base_beside_the_fact() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::default();
    state.last_result = Some(result());
    let model = SummaryModel::from_state(&state, String::new(), false);
    let train = model.train.unwrap();
    assert_eq!(
        (train.fact, train.base, train.variant),
        (11.0, Some(12.0), 17.0)
    );
    assert_eq!(train.reference(), 12.0);
    let hold = model.holdout.unwrap();
    assert_eq!((hold.fact, hold.base, hold.variant), (3.0, Some(4.0), 8.0));
    let mut no_base = result();
    no_base.base_holdout = None;
    state.last_result = Some(no_base);
    let hold = SummaryModel::from_state(&state, String::new(), false)
        .holdout
        .unwrap();
    assert_eq!((hold.base, hold.reference()), (None, 3.0));
}

/// An empty answer with the user's own edits still in the column is their variant, not "the
/// current settings": it is judged, never waved through as "nothing better".
#[test]
fn an_empty_answer_over_hand_edits_is_still_judged() {
    let mut r = result();
    r.values.clear();
    assert_eq!(verdict_of(None, None, None, Some(&r), true), Verdict::Apply);
    assert_eq!(
        verdict_of(None, None, None, Some(&r), false),
        Verdict::NoBetter
    );
}

/// An answer that moved no field is the current settings, so no verdict may advise applying
/// it or call it an unchecked variant.
#[test]
fn empty_answer_is_not_a_variant() {
    let mut r = result();
    r.values.clear();
    // An answer that moved nothing is the strategies' own replay, which the model over-estimates
    // on this scope: V1 (= base) beats the fact on both slices.
    r.train = r.base_train.clone().unwrap();
    r.holdout = r.base_holdout.clone();
    assert!(r.train.profit > r.fact_train.profit);
    let with_holdout = verdict_of(None, None, None, Some(&r), false);
    let mut whole = r.clone();
    whole.holdout = None;
    whole.fact_holdout = None;
    let without_holdout = verdict_of(None, None, None, Some(&whole), false);
    assert_eq!(
        with_holdout,
        Verdict::NoBetter,
        "empty answer judged as a variant"
    );
    assert_eq!(
        without_holdout,
        Verdict::NoBetter,
        "empty answer shown as an unchecked variant"
    );
}

/// Fatal refusal must not override a running search or a current successful result.
#[test]
fn running_refusal_and_hand_edit_precedence_is_explicit() {
    let running = (4, 13, 307, Some(Duration::from_secs(6)), 107, false);
    assert_eq!(
        verdict_of(Some(running), Some(2), Some("refused"), None, true),
        Verdict::Running {
            done: 4,
            total: 13,
            permille: 307,
            left: running.3,
            points: 107,
            stopping: false,
        }
    );
    assert_eq!(
        verdict_of(None, Some(2), None, Some(&result()), true),
        Verdict::Apply
    );
    assert!(matches!(
        verdict_of(None, Some(2), None, None, true),
        Verdict::Cannot(_)
    ));
    assert_eq!(
        verdict_of(None, None, Some("refused"), None, true),
        Verdict::Cannot("refused".into())
    );
    assert_eq!(
        verdict_of(None, None, Some("old refusal"), Some(&result()), true),
        Verdict::Apply
    );
    assert_eq!(
        verdict_of(None, None, None, None, true),
        Verdict::Unchecked(Unchecked::HandEdited)
    );
    assert_eq!(verdict_of(None, None, None, None, false), Verdict::Idle);
}

/// Reusing sugg_note as a fatal refusal would turn a successful range fallback into Cannot.
#[test]
fn informational_range_note_does_not_refuse_a_successful_search() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::default();
    state.last_result = Some(result());
    state.sugg_note =
        Some(rust_i18n::t!("analytics.ticks.range_set_aside", fields = "StopLoss").to_string());
    let model = SummaryModel::from_state(&state, String::new(), false);
    assert_eq!(model.verdict, Verdict::Apply);
    assert!(
        model
            .warnings
            .iter()
            .any(|w| w == state.sugg_note.as_ref().unwrap())
    );
}

/// An expired forecast without measured restart throughput must disappear instead of claiming zero.
#[test]
fn running_time_left_is_unknown_when_the_unmeasured_forecast_expires() {
    // The summary title translates; the first lookup must not run on the 2 MiB test stack.
    crate::test_locale::warm();
    let mut state = TicksState::default();
    let started = std::time::Instant::now() - Duration::from_secs(8);
    state.sugg = super::super::state::SuggState::Running {
        handle: moon_core::db::tuner::threshold_search::SearchHandle::new(),
        total: 13,
        parallel: 1,
        started,
        estimate: Some(Duration::from_secs(6)),
        sample: (23, 9),
        stopping: false,
        planned: 0.0,
        shown: std::cell::Cell::new(0),
    };
    let model = SummaryModel::from_state(&state, String::new(), false);
    assert_eq!(
        model.verdict,
        Verdict::Running {
            done: 0,
            total: 13,
            permille: 0,
            left: None,
            points: 0,
            stopping: false,
        }
    );
}

/// Editing the next run's training share must not relabel a running holdout as whole-period.
#[test]
fn running_sentence_uses_the_launched_sample_after_dropdown_changes() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::default();
    state.start_search(
        moon_core::db::tuner::threshold_search::SearchHandle::new(),
        11,
        1,
        std::time::Instant::now(),
        None,
        (23, 9),
        0.0,
    );
    state.train_pct = 100;
    let model = SummaryModel::from_state(&state, String::new(), false);
    assert_eq!(
        model.sentence,
        rust_i18n::t!("analytics.ticks.sum.running", n = 23, hold = 9)
    );
    assert_ne!(
        model.sentence,
        rust_i18n::t!("analytics.ticks.sum.running_whole", n = 32)
    );
}

/// Entry-point work must remain visible between restarts, while plain searches omit zero work.
#[test]
fn running_progress_keeps_entry_points_only_when_nonzero() {
    let _locale = crate::test_locale::force("en");
    assert_eq!(
        super::progress_text(3, 11, 107),
        "Starts: 3 of 11 · entry points: 107"
    );
    assert_eq!(super::progress_text(3, 11, 0), "Starts: 3 of 11");
}

/// Leaving timing or refusal behind on scope invalidation would describe the previous scope.
#[test]
fn invalidation_retires_search_timing_and_refusal_with_the_result() {
    let mut state = TicksState::default();
    state.last_result = Some(result());
    state.last_search_elapsed = Some(Duration::from_secs(9));
    state.sugg_refusal = Some("old scope".into());
    state.invalidate();
    assert!(state.last_result.is_none());
    assert!(state.last_search_elapsed.is_none());
    assert!(state.sugg_refusal.is_none());
}

/// Counting open profit or dropping the baseline would prevent checking the closed holdout verdict.
#[test]
fn holdout_row_preserves_closed_profits_and_explains_its_open_trades() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::default();
    let mut found = result();
    found.holdout_open = 2;
    found.holdout_open_profit = 4.75;
    found.holdout_loses = true;
    state.last_result = Some(found);
    let model = SummaryModel::from_state(&state, String::new(), false);
    let fact = model
        .fact_holdout
        .as_ref()
        .expect("shared Fact baseline line");
    assert_eq!((fact.n, fact.profit), (9, 3.0));
    let row = model.holdout.unwrap();
    assert_eq!((row.n, row.fact, row.variant), (9, 3.0, 8.0));
    let line = row.open_line.unwrap();
    assert!(line.contains("Not closed in the tape: 2") && line.contains("4.75"));
    assert_eq!(model.verdict, Verdict::DontApply(Why::HoldoutOpen { k: 2 }));
}

/// A stale result must lose its slice rows; a hand variant still explains its own open trades.
#[test]
fn summary_reads_the_displayed_point_and_its_open_profit() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::default();
    state.last_result = Some(result());
    state.set_variant("StopLoss", "1.7".into());
    state.var_open = 3;
    state.var_open_profit = 7.25;
    let model = SummaryModel::from_state(&state, String::new(), false);
    assert_eq!(model.verdict, Verdict::Unchecked(Unchecked::HandEdited));
    assert!(model.train.is_none() && model.holdout.is_none());
    assert!(model.details.is_empty());
    assert!(
        model
            .warnings
            .iter()
            .any(|w| w.contains("Not closed in the tape: 3") && w.contains("7.25"))
    );
}

/// Dropping the no-op filter or using the raw key for Differs would misstate changed fields.
#[test]
fn changed_header_counts_only_differing_fields_and_localizes_varies() {
    let _locale = crate::test_locale::force("ru");
    let mut state = TicksState::default();
    state.set_variant("StopLoss", "1.7".into());
    state.set_variant("SellPrice", "2.3".into());
    state.set_variant("StopLossDelay", "6".into());
    state.data.apply(Ok(TicksData {
        now: HashMap::from([
            ("StopLoss".into(), NowValue::Same("1.7".into())),
            ("SellPrice".into(), NowValue::Differs),
            ("StopLossDelay".into(), NowValue::Same("0".into())),
        ]),
        ..Default::default()
    }));
    let model = SummaryModel::from_state(&state, String::new(), false);
    assert_eq!(model.changes.len(), 2);
    assert!(!model.changes.iter().any(|r| r.key == "StopLoss"));
    assert_eq!(
        model
            .changes
            .iter()
            .find(|r| r.key == "SellPrice")
            .unwrap()
            .old,
        "разные"
    );
    assert_eq!(model.changed_header, "Что поменялось · полей: 2");
}

/// A blank stored field must remain an explicit muted absence before the change arrow.
#[test]
fn changed_fields_show_absence_for_missing_empty_and_whitespace_old_values() {
    // The summary title translates; the first lookup must not run on the 2 MiB test stack.
    crate::test_locale::warm();
    for old in [None, Some(""), Some("  \t")] {
        let mut state = TicksState::default();
        state.set_variant("PriceToSwitch2Stop", "-2".into());
        let mut data = TicksData::default();
        if let Some(old) = old {
            data.now
                .insert("PriceToSwitch2Stop".into(), NowValue::Same(old.into()));
        }
        state.data.apply(Ok(data));
        let model = SummaryModel::from_state(&state, "fixture".into(), false);
        assert_eq!(model.changes.len(), 1);
        assert_eq!(model.changes[0].old, "—");
        assert_eq!(model.changes[0].new, "-2");
    }
    let changes = vec![("PriceToSwitch2Stop".into(), "-2".into())];
    for old in ["0", "-1"] {
        let now = HashMap::from([("PriceToSwitch2Stop".into(), NowValue::Same(old.into()))]);
        assert_eq!(super::change_rows(&changes, &now, &[], false)[0].old, old);
    }
    let now = HashMap::from([("PriceToSwitch2Stop".into(), NowValue::Same("-2".into()))]);
    assert!(super::change_rows(&changes, &now, &[], false).is_empty());
}

/// Capture a synthetic consent for the state tests without connecting to a real core.
fn consent(state: &TicksState) -> WriteConfirm {
    WriteConfirm {
        write: InlineWrite {
            authority: SaveAuthority {
                producer: crate::analytics::tuner::save::SaveProducer::Selection,
                dialog_seq: 7,
                workspace_generation: Some(9),
                workspace_cores: Some(vec![33]),
                targets: vec![(303, Some(33))],
            },
            targets: vec![SaveTarget {
                sid: 303,
                core: Some(33),
                name: "fixture".into(),
            }],
            changes: state.variant_changes(),
        },
        name: "fixture".into(),
        core: "test core".into(),
        n: state.variant_changes().len(),
        holdout_worse: false,
        reason: None,
        warns: Vec::new(),
    }
}

/// Omitting consent retirement would leave a previous V1 confirm visible after a field edit.
#[test]
fn editing_or_clearing_a_variant_retires_inline_consent() {
    let mut state = TicksState::default();
    state.set_variant("StopLoss", "1.7".into());
    state.write_confirm = Some(consent(&state));
    state.sugg_refusal = Some("old point".into());
    state.set_variant("StopLoss", "2.6".into());
    assert!(state.write_confirm.is_none());
    assert!(state.sugg_refusal.is_none());
    assert_eq!(
        state.variant_changes(),
        vec![("StopLoss".to_string(), "2.6".to_string())]
    );
    state.write_confirm = Some(consent(&state));
    state.set_variant("StopLoss", String::new());
    assert!(state.write_confirm.is_none());
    assert!(!state.has_changes());
}

/// A scope change must retire inline consent while preserving the user's variant draft.
#[test]
fn invalidation_retires_inline_consent_and_keeps_the_draft() {
    let mut state = TicksState::default();
    state.set_variant("StopLoss", "1.7".into());
    state.write_confirm = Some(consent(&state));
    state.invalidate();
    assert!(state.write_confirm.is_none());
    assert_eq!(
        state.variant_changes(),
        vec![("StopLoss".to_string(), "1.7".to_string())]
    );
}

/// Launching another search must not keep the previous point's consent or refusal alive.
#[test]
fn a_search_start_retires_inline_consent_before_publishing_running() {
    let mut state = TicksState::default();
    state.set_variant("StopLoss", "1.7".into());
    state.write_confirm = Some(consent(&state));
    state.sugg_refusal = Some("previous run".into());
    state.start_search(
        moon_core::db::tuner::threshold_search::SearchHandle::new(),
        13,
        1,
        std::time::Instant::now(),
        Some(Duration::from_secs(6)),
        (23, 9),
        0.0,
    );
    assert!(state.write_confirm.is_none());
    assert!(state.sugg_refusal.is_none());
    assert!(matches!(
        state.sugg,
        super::super::state::SuggState::Running { total: 13, .. }
    ));
    assert_eq!(
        state.variant_changes(),
        vec![("StopLoss".to_string(), "1.7".to_string())]
    );
}

/// Stop keeps the run's generation, so its answer still lands; a later hard stop drops it.
#[test]
fn finish_search_keeps_the_generation_until_a_hard_stop() {
    // The summary title translates; the first lookup must not run on the 2 MiB test stack.
    crate::test_locale::warm();
    let mut state = TicksState::default();
    let handle = moon_core::db::tuner::threshold_search::SearchHandle::new();
    state.start_search(
        handle.clone(),
        13,
        1,
        std::time::Instant::now(),
        None,
        (23, 9),
        0.0,
    );
    let seq = state.sugg_seq;
    state.finish_search();
    // A second press while the run winds down changes nothing.
    state.finish_search();
    assert_eq!(state.sugg_seq, seq);
    assert!(matches!(
        state.sugg,
        super::super::state::SuggState::Running { stopping: true, .. }
    ));
    assert!(handle.is_cancelled() && handle.keeps());
    // The card disables Stop from the verdict's `stopping`.
    let model = SummaryModel::from_state(&state, String::new(), false);
    assert!(matches!(
        model.verdict,
        Verdict::Running { stopping: true, .. }
    ));
    state.stop_search(SearchStop::Scope);
    assert_ne!(state.sugg_seq, seq);
    assert!(matches!(state.sugg, super::super::state::SuggState::Idle));
    assert!(handle.is_cancelled() && !handle.keeps());
}

/// A strategy write's re-read is held for a running search instead of reloading the table
/// under it: the save's confirmation watch re-read the table up to two minutes after Save, and
/// that reload stopped the search started meanwhile (v0.68.3, a run of an hour lost unseen).
#[test]
fn a_write_reread_waits_for_a_running_search() {
    crate::test_locale::warm();
    let mut state = TicksState::default();
    assert!(!state.defer_reread(), "an idle card reads at once");
    assert!(!state.reread_pending);
    let handle = moon_core::db::tuner::threshold_search::SearchHandle::new();
    state.start_search(
        handle.clone(),
        13,
        1,
        std::time::Instant::now(),
        None,
        (23, 9),
        0.0,
    );
    let seq = state.sugg_seq;
    assert!(state.defer_reread());
    assert!(state.reread_pending);
    assert_eq!(state.sugg_seq, seq);
    assert!(matches!(
        state.sugg,
        super::super::state::SuggState::Running { .. }
    ));
    assert!(!handle.is_cancelled());
    // A hard stop leaves the held read owed: whatever reloads next reads the written values.
    state.stop_search(SearchStop::Model);
    assert!(state.reread_pending);
    // A scope change reads the new scope whole; the held read is not carried to it.
    state.invalidate();
    assert!(!state.reread_pending);
}

/// The strategy write's re-read of the Entry/Exit axis goes through the deferring entry, and
/// the search's landing runs what was held. Reverting either — the write's arm back to the full
/// `reload_ticks`, or the landing forgetting the flag — brings back the lost hour-long search or
/// leaves the written values unread; the state test above cannot see either, as both live on
/// the view.
#[test]
fn the_write_reread_is_deferred_and_run_at_landing() {
    let tuner = include_str!("../../mod.rs");
    let active = tuner
        .split_once("fn reload_active_tuner(")
        .expect("reload_active_tuner")
        .1
        .split_once("\n    }")
        .expect("function boundary")
        .0;
    assert!(active.contains("StratMode::Ticks => self.reload_ticks_after_write(cx)"));
    assert!(!active.contains("StratMode::Ticks => self.reload_ticks(cx)"));
    let variants = include_str!("../variants.rs");
    let landing = variants
        .split_once("ticks search: #{seq} answered after")
        .expect("search completion")
        .1
        .split_once("fn poll_ticks_search")
        .expect("completion boundary")
        .0;
    assert!(landing.contains("if this.ticks[axis].reread_pending {"));
}

/// A search a reload or a scope change cut short says so on the card, with the column empty,
/// until the next search starts; a stop with nothing running says nothing.
#[test]
fn a_cut_search_says_why_on_the_card() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::default();
    state.stop_search(SearchStop::Reload);
    assert_eq!(state.stopped_by, None);
    let start = |state: &mut TicksState| {
        state.start_search(
            moon_core::db::tuner::threshold_search::SearchHandle::new(),
            13,
            1,
            std::time::Instant::now(),
            None,
            (23, 9),
            0.0,
        );
    };
    start(&mut state);
    let running = SummaryModel::from_state(&state, String::new(), false);
    assert_eq!(running.stopped, None);
    state.invalidate();
    let cut = SummaryModel::from_state(&state, String::new(), false);
    assert!(!cut.can_reset, "the cut run landed nothing");
    let scope_note = cut.stopped.expect("the scope change is said");
    assert_ne!(scope_note, "analytics.ticks.sum.cut_scope", "translated");
    start(&mut state);
    assert_eq!(
        SummaryModel::from_state(&state, String::new(), false).stopped,
        None
    );
    state.stop_search(SearchStop::Reload);
    let reload_note = SummaryModel::from_state(&state, String::new(), false)
        .stopped
        .expect("the reload is said");
    assert_ne!(reload_note, scope_note);
    // Another scope with no search running: the earlier cut is not this scope's to say.
    state.invalidate();
    assert_eq!(
        SummaryModel::from_state(&state, String::new(), false).stopped,
        None
    );
    start(&mut state);
    state.stop_search(SearchStop::WindowClosed);
    assert_eq!(
        SummaryModel::from_state(&state, String::new(), false).stopped,
        None
    );
}

/// A stopped run shows its answer as a finished one, with the Stop said among the warnings.
#[test]
fn a_stopped_result_reads_as_finished_with_its_note() {
    let mut state = TicksState::default();
    let mut found = result();
    found.stats.stopped = true;
    state.last_result = Some(found);
    state.sugg_note = Some("stopped note".into());
    let model = SummaryModel::from_state(&state, String::new(), false);
    assert!(!matches!(
        model.verdict,
        Verdict::Running { .. } | Verdict::Cannot(_) | Verdict::Idle
    ));
    assert!(model.warnings.iter().any(|w| w == "stopped note"));
}

/// Stopped before any variant: the empty state carries the Stop's own reason.
#[test]
fn a_stop_before_any_variant_is_the_cannot_state() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::default();
    let empty = rust_i18n::t!("analytics.ticks.sum.stopped_empty").to_string();
    state.sugg_note = Some(empty.clone());
    state.sugg_refusal = Some(empty.clone());
    let model = SummaryModel::from_state(&state, String::new(), false);
    assert_eq!(model.verdict, Verdict::Cannot(empty));
}

/// While the run winds down there is no time left to promise.
#[test]
fn a_stopping_run_shows_no_time_left() {
    // The summary title translates; the first lookup must not run on the 2 MiB test stack.
    crate::test_locale::warm();
    let mut state = TicksState::default();
    state.sugg = super::super::state::SuggState::Running {
        handle: moon_core::db::tuner::threshold_search::SearchHandle::new(),
        total: 13,
        parallel: 1,
        started: std::time::Instant::now(),
        estimate: Some(Duration::from_secs(600)),
        sample: (23, 9),
        stopping: true,
        planned: 0.0,
        shown: std::cell::Cell::new(0),
    };
    let model = SummaryModel::from_state(&state, String::new(), false);
    assert!(matches!(
        model.verdict,
        Verdict::Running {
            left: None,
            stopping: true,
            ..
        }
    ));
}

/// The note a landing run leaves, for every way it can end.
#[test]
fn a_landing_run_picks_its_note() {
    use super::super::state::{StopOutcome, stopped_note};
    let _locale = crate::test_locale::force("en");
    let after = |n: usize, m: usize| {
        rust_i18n::t!("analytics.ticks.sum.stopped_after", n = n, m = m).to_string()
    };
    let empty = rust_i18n::t!("analytics.ticks.sum.stopped_empty").to_string();
    let found = || StopOutcome::Found {
        restarts: 4,
        requested: 13,
    };
    let missed = |too_few| StopOutcome::Missed {
        too_few,
        note: "miss".into(),
        completed: 2,
        launched: 13,
    };
    let launch = || Some("set aside".to_string());
    // Not stopped: an answer keeps the launch's note, a miss replaces it.
    assert_eq!(
        stopped_note(false, found(), false, launch()),
        (launch(), None)
    );
    let miss = (Some("miss".to_string()), Some("miss".to_string()));
    assert_eq!(stopped_note(false, missed(false), true, launch()), miss);
    // Stopped answer: the launch's note first, then how much of the run stands behind it.
    assert_eq!(
        stopped_note(true, found(), false, launch()),
        (Some(format!("set aside {}", after(4, 13))), None)
    );
    assert_eq!(
        stopped_note(true, found(), false, None),
        (Some(after(4, 13)), None)
    );
    // A sample too small to search keeps its own reason.
    assert_eq!(stopped_note(true, missed(true), true, launch()), miss);
    // Stopped miss with a candidate in В1: never "no variants".
    assert_eq!(
        stopped_note(true, missed(false), true, launch()),
        (Some(after(2, 13)), Some("miss".to_string()))
    );
    // Stopped before anything: the Stop is the refusal.
    assert_eq!(
        stopped_note(true, missed(false), false, launch()),
        (Some(empty.clone()), Some(empty))
    );
}

/// Judge the published rows the way a finished tape stage does: their scope and the model.
fn judge(state: &mut TicksState) {
    state.mark_rows_judged();
    state.judged_under = Some(moon_core::db::tuner::ticks::ModelSettings::default());
}

/// Issue #1332: a report that moves under the SAME selected strategy must not take Save and
/// Make a copy away. The values a write sends are the variant's, already on screen; a live fleet
/// moves the report faster than a reload ends, and gating on a settled reload kept the buttons
/// off for as long as the strategy traded. Breaks when the gate goes back to the report's
/// staleness, to the reload's `Loading` state or to its tape stage.
#[test]
fn a_report_reload_of_the_same_scope_keeps_the_write_gate_open() {
    let mut state = TicksState::default();
    assert!(!state.write_scope_settled(), "nothing loaded yet");
    state.publish(Ok(TicksData::default()), false);
    assert!(
        !state.write_scope_settled(),
        "rows published but not judged by their tape stage yet"
    );
    judge(&mut state);
    assert!(state.write_scope_settled());

    // A trade closes: the report moves and the card reloads the same scope.
    state.mark_report_stale();
    state.data.begin();
    state.kpi.begin();
    state.tape_reading = true;
    assert!(
        state.write_scope_settled(),
        "a report reload of the same scope keeps the gate open"
    );
    state.publish(Ok(TicksData::default()), false);
    assert!(
        state.write_scope_settled(),
        "the same scope's next rows keep the gate open through their tape stage"
    );
}

/// A station filing republishes the same scope's rows blank and every newly closed trade's tape
/// brings one, so the gate stays open through the re-replay; the consent says its warnings may
/// be incomplete instead. Breaks when `judged_under` returns to the gate, or when the consent's
/// warning list stops asking `rows_unjudged`.
#[test]
fn a_re_replay_of_the_same_scope_keeps_the_gate_and_flags_the_consent() {
    let mut state = TicksState::default();
    state.publish(Ok(TicksData::default()), false);
    judge(&mut state);
    assert!(state.write_scope_settled());
    assert!(!state.rows_unjudged());
    // A filing: `refresh_station_tape` forgets the model the rows were judged under.
    state.judged_under = None;
    assert!(state.write_scope_settled());
    assert!(state.rows_unjudged());
    judge(&mut state);
    state.tape_reading = true;
    assert!(state.rows_unjudged(), "a tape stage still reading");
    let warns = include_str!("../variants.rs")
        .split("fn ticks_write_warns(")
        .nth(1)
        .and_then(|tail| tail.split("\n    }").next())
        .expect("the consent's warning list");
    assert!(warns.contains("if self.ticks[axis].rows_unjudged()"));
}

/// The reason the gate exists: after the selection changes, the card still shows the previous
/// strategy's rows, and nothing may be written until the new scope's rows are published AND
/// judged. A tape stage that re-judges the PREVIOUS rows (a model-settings change landing
/// before the new load) must not open it. Breaks when the scope revision is dropped or when the
/// judged mark follows the tape stage instead of the rows it judged.
#[test]
fn a_scope_change_closes_the_write_gate_until_its_own_rows_are_judged() {
    let mut state = TicksState::default();
    state.publish(Ok(TicksData::default()), false);
    judge(&mut state);
    assert!(state.write_scope_settled());

    state.invalidate();
    assert!(
        !state.write_scope_settled(),
        "the previous scope's rows are on screen"
    );
    judge(&mut state);
    assert!(
        !state.write_scope_settled(),
        "re-judging the previous scope's rows proves nothing about the new scope"
    );
    state.publish(Ok(TicksData::default()), false);
    assert!(
        !state.write_scope_settled(),
        "the new scope's rows are published, their tape is not judged yet"
    );
    judge(&mut state);
    assert!(state.write_scope_settled());
}

/// A report catch-up that keeps the rows under an unchanged reload key keeps rows that ARE the
/// current scope's, even when the scope revision moved since (a shared-filter reload matching
/// the same deals); without the stamp the buttons stayed grey until the next trade. Breaks
/// when the skip path stops adopting the rows.
#[test]
fn rows_kept_by_a_report_catch_up_are_the_current_scopes() {
    let mut state = TicksState::default();
    state.publish(Ok(TicksData::default()), false);
    judge(&mut state);
    state.invalidate();
    assert!(!state.write_scope_settled());
    state.adopt_resumed_rows();
    assert!(state.write_scope_settled());
    // The skip path is the one caller, and it stamps the rows it resumes.
    assert!(
        include_str!("../load.rs")
            .contains("this.ticks.resume();\n                    this.ticks.adopt_resumed_rows();")
    );
}

/// While a same-scope reload reads, the card stands in its last verdict, but the consent must
/// judge the variant now in the column: a search that landed during the reload with a worse
/// holdout must still carry its bold reason. Breaks when `ticks_begin_write` goes back to the
/// stand-in verdict.
#[test]
fn the_consent_judges_the_current_variant_while_the_card_reloads() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::default();
    state.data.apply(Ok(TicksData::default()));
    state.tape_reading = true;
    let mut worse = result();
    worse.holdout.as_mut().unwrap().profit = 3.5;
    worse.holdout_loses = true;
    state
        .variant
        .insert("TakeProfit".to_string(), "1.5".to_string());
    state.result_variant = state.variant_changes();
    state.last_result = Some(worse);
    let model = SummaryModel::from_state(&state, "fixture".into(), false);
    assert!(model.loading, "precondition: the card reads tape");
    assert_ne!(
        model.verdict,
        Verdict::DontApply(Why::HoldoutWorse(Against::Base)),
        "precondition: the card stands in its last verdict"
    );
    let (verdict, sentence) = super::consent_verdict(&state, &model);
    assert_eq!(
        verdict,
        Verdict::DontApply(Why::HoldoutWorse(Against::Base))
    );
    assert!(!sentence.is_empty());

    // A hand edit since the search: the answer no longer speaks for the column.
    state
        .variant
        .insert("TakeProfit".to_string(), "1.7".to_string());
    let model = SummaryModel::from_state(&state, "fixture".into(), false);
    assert_eq!(
        super::consent_verdict(&state, &model).0,
        Verdict::Unchecked(Unchecked::HandEdited)
    );
    // The write's consent is built from it, not from the card's stand-in.
    let begin = include_str!("../summary.rs")
        .split("fn ticks_begin_write(")
        .nth(1)
        .and_then(|tail| tail.split("\n    }").next())
        .expect("the write's entry point");
    assert!(begin.contains("consent_verdict(&self.ticks[axis], &model)"));
    assert!(!begin.contains("model.verdict"));
}

/// The Parameters header lights Save and Make a copy from the write gate alone, not from the
/// card's loading face: a report reload of the same scope shows the scope's last verdict and
/// keeps the buttons. Breaks when `!m.loading` returns to the header's condition.
#[test]
fn the_header_write_ignores_a_same_scope_reload() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::default();
    state.data.apply(Ok(TicksData::default()));
    state.tape_reading = true;
    state
        .variant
        .insert("MShotPrice".to_string(), "1.5".to_string());
    let mut model = SummaryModel::from_state(&state, "fixture".into(), false);
    assert!(model.loading, "precondition: the card reads tape");
    model.write_enabled = true;
    assert!(super::card::header_write_enabled(&model));
    model.write_enabled = false;
    assert!(!super::card::header_write_enabled(&model));
}

/// "Recount on request only" holds the rows of the current scope: a report move marks them
/// behind instead of dirtying them, and a load that finished under a newer commit does the
/// same. Switched off, or over a scope that changed, the card reloads as it always did, and a
/// failed read still owes its retry. Breaks when the switch stops holding (the card reloads on
/// every closed trade) or holds what it must not (a new scope, a failure).
#[test]
fn recount_on_request_holds_report_moves_of_the_current_scope_only() {
    let mut state = TicksState::default();
    state.publish(Ok(TicksData::default()), false);
    judge(&mut state);
    state.dirty = false;

    state.mark_report_stale();
    assert!(state.dirty, "the switch is off: a report move reloads");
    assert!(!state.behind());

    state.dirty = false;
    state.manual_refresh = true;
    state.mark_report_stale();
    assert!(!state.dirty, "held: no reload");
    assert!(state.behind(), "held: the card says it is behind");

    state.settle_reload(true, false);
    assert!(
        !state.dirty && state.report_behind,
        "a newer commit during the read is held"
    );
    state.settle_reload(false, false);
    assert!(
        !state.dirty && !state.report_behind,
        "a read of the latest report catches up"
    );
    state.settle_reload(true, true);
    assert!(state.dirty, "a failed read owes its retry");

    state.dirty = false;
    state.report_behind = true;
    state.tape_behind = true;
    state.pending_search = Some(None);
    state.invalidate();
    assert!(
        !state.behind() && state.pending_search.is_none(),
        "a scope change drops what the previous scope was behind on"
    );
    state.mark_report_stale();
    assert!(state.dirty, "the previous scope's rows are never held");
}

/// The switch survives a restart through the axis' persisted settings. Breaks when `saved` or
/// `restore` leaves it out.
#[test]
fn recount_on_request_is_persisted_with_the_axis() {
    let mut state = TicksState::default();
    state.manual_refresh = true;
    let saved = state.saved();
    assert!(saved.manual_refresh);
    let mut back = TicksState::default();
    back.restore(&saved);
    assert!(back.manual_refresh);
}

/// A gain of `total` whose best trade made `best`.
fn gain(total: f64, best: f64) -> Gain {
    Gain {
        total,
        best,
        unknown: 0,
    }
}

/// The held-back score of a value beside the answer.
fn step(profit: f64) -> Option<Neighbour> {
    let score = VariantScore {
        tally: tally(9, profit),
        ..VariantScore::default()
    };
    Some(Neighbour {
        value: "1".into(),
        train: score.clone(),
        holdout: Some(score),
    })
}

/// Checks of an answer over [`result`], whose current settings made 4.0 on the held-back trades.
fn checks(best: f64, below: Option<Neighbour>, above: Option<Neighbour>) -> Checks {
    Checks {
        train: gain(5.0, 1.0),
        holdout: Some(gain(4.0, best)),
        neighbours: vec![FieldNeighbours {
            key: "TakeProfit".into(),
            value: "1.5".into(),
            below,
            above,
        }],
    }
}

/// An advice to apply stands only when the gain outlives its best trade on both slices and the
/// values beside the answer hold on the held-back trades; the model's search, which has no such
/// checks, is judged as before.
///
/// Mutation: check the gain over all the trades alone, and the second case applies.
#[test]
fn an_answer_that_rests_on_one_trade_or_one_value_is_not_advised() {
    let r = result();
    let verdict =
        |checks: Option<Checks>| super::checked_verdict(Verdict::Apply, Some(&r), checks.as_ref());
    assert_eq!(verdict(None), Verdict::Apply);
    assert_eq!(
        verdict(Some(checks(1.0, step(4.0), step(9.0)))),
        Verdict::Apply
    );
    assert_eq!(
        verdict(Some(checks(4.0, step(4.0), step(9.0)))),
        Verdict::DontApply(Why::OneTrade)
    );
    assert_eq!(
        verdict(Some(checks(1.0, step(3.9), step(9.0)))),
        Verdict::DontApply(Why::Neighbours { n: 1 })
    );
    assert_eq!(
        verdict(Some(checks(1.0, None, step(9.0)))),
        Verdict::Unchecked(Unchecked::RangeEnd)
    );
    let refused = Verdict::DontApply(Why::NoGain);
    let kept = super::checked_verdict(refused.clone(), Some(&r), Some(&checks(1.0, None, None)));
    assert_eq!(kept, refused);
}

/// Both checks are on the card with their marks, whatever the verdict says; a hand edit takes
/// them off with the answer they are about.
#[test]
fn the_card_shows_both_checks_of_the_answer_in_the_column() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::default();
    state.land_result(result(), Some(checks(4.0, None, step(9.0))), 0, None);
    let model = SummaryModel::from_state(&state, String::new(), false);
    let marks: Vec<_> = model.checks.iter().map(|row| row.passed).collect();
    assert_eq!(marks, [Some(false), None]);
    state.set_variant("SellPrice", "2".into());
    assert!(
        SummaryModel::from_state(&state, String::new(), false)
            .checks
            .is_empty()
    );
}

/// Tapes went under a search: its variants were run over different ones, so whatever its figures
/// say it advises nothing, and says how many went.
///
/// Mutation: land it as any answer, and a variant that lost fewer losing tapes is told to be
/// applied.
#[test]
fn an_answer_that_lost_tapes_advises_nothing() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::new(TicksAxis::Backtest);
    let verdict = |state: &TicksState| super::state_verdict(state, None, None);
    state.land_result(result(), None, 0, None);
    let whole = verdict(&state);
    assert!(!matches!(whole, Verdict::Unchecked(Unchecked::Lost(_))));
    state.land_result(result(), None, 3, None);
    let lost = verdict(&state);
    assert_eq!(lost, Verdict::Unchecked(Unchecked::Lost(3)));
    let said = super::sentence(state.axis, &lost, 0, 0, 0);
    assert!(said.contains('3'), "{said}");
}

/// Candles came to a search's tapes after it: whatever its figures say it advises nothing and says
/// why, and the same answer over tapes that got none is judged as any other.
///
/// Mutation: leave the answer as it landed, and V1 is offered for saving as proven over candles
/// nobody looked at.
#[test]
fn an_answer_found_on_other_candles_advises_nothing() {
    let _locale = crate::test_locale::force("en");
    let mut state = TicksState::new(TicksAxis::Backtest);
    let sample = crate::analytics::tuner::ticks::tapes::Sample::outdated(&mut state.tapes);
    let now = state.tapes.sample();
    let verdict = |state: &TicksState| super::state_verdict(state, None, None);
    state.land_result(result(), None, 0, Some(now));
    assert_ne!(verdict(&state), Verdict::Unchecked(Unchecked::OldCandles));
    state.land_result(result(), None, 0, Some(sample));
    let old = verdict(&state);
    assert_eq!(old, Verdict::Unchecked(Unchecked::OldCandles));
    let said = super::sentence(state.axis, &old, 0, 0, 0);
    assert!(said.contains("5m candles"), "{said}");
    // Nothing of a finished search keeps "Count" from being pressed.
    assert!(state.search_available());
}

/// The verdict of a finished search stands above the fields whatever is typed into V1, for a line
/// that came or went would move the field under the caret (issue #1342). Only a search brings it.
///
/// Mutation: pin it by the answer or the refusal on hand, and a keystroke drops it.
#[test]
fn a_typed_value_never_takes_the_verdict_off_the_fields() {
    crate::test_locale::warm();
    let mut state = TicksState::new(TicksAxis::Backtest);
    state.set_variant("StopLoss", "-3".into());
    assert!(!is_verdict_pinned(&state));
    state.refuse_search("nothing ticked".into());
    assert!(is_verdict_pinned(&state));
    for typed in ["-2", "", "-1"] {
        state.set_variant("StopLoss", typed.into());
        assert!(is_verdict_pinned(&state), "typed {typed:?}");
    }
    state.invalidate();
    assert!(!is_verdict_pinned(&state));
    let mut model = TicksState::default();
    model.refuse_search("nothing ticked".into());
    assert!(!is_verdict_pinned(&model));
}
