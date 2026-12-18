//! Variant scores and where a search's answer lands in В1.

use std::collections::HashMap;

use super::land_answer;

/// One core's copy of report uid 7 with its own strategy's exit target.
fn prepared_on(core: u64, take: &str) -> super::PreparedDeal {
    use moon_core::feed::types::{Side, Tick};
    use std::sync::Arc;

    let mut deal = crate::test_support::fixtures::deals(1).pop().unwrap();
    deal.core_uid = core;
    deal.report_uid = 7;
    deal.kind = "PumpsDetection".into();
    let tick = |offset, price| Tick {
        time_ms: (deal.buy_ms + offset) as f64,
        price,
        qty: 1.0,
        side: Side::Buy,
    };
    let ticks = Arc::from([tick(0, 10.0), tick(1_000, 11.0), tick(15_000, 12.0)]);
    super::PreparedDeal {
        deal,
        ticks,
        entry_line: None,
        trail_ms: 0,
        own: Arc::new(cells(&[("SellPrice", take), ("StopLoss", "-50")])),
    }
}

/// The base excludes core 2. Core 3 stays in the cut but cannot close the variant.
/// Its empty result must not absorb core 4's plan, including on a cached rescore.
#[test]
fn fresh_and_cached_scores_keep_equal_report_uids_on_their_own_cores() {
    use super::super::state::DealId;

    let mut sample = vec![
        prepared_on(1, "5"),
        prepared_on(2, "50"),
        prepared_on(3, "9"),
        prepared_on(4, "8"),
    ];
    sample[2].ticks = std::sync::Arc::from(&sample[2].ticks[..2]);
    sample[3].deal.spent = 20.0;
    sample[3].deal.fact_pnl = 4.0;
    // Both lack a report number. One has the same replica number as core 1's report.
    for record in [7, 8] {
        let mut row = prepared_on(1, "5");
        row.deal.report_uid = 0;
        row.deal.record_id = record;
        sample.push(row);
    }
    let key = super::CutKey {
        rows_rev: 1,
        deals: sample.iter().map(|d| (d.deal.key(), d.trail_ms)).collect(),
        kind: "PumpsDetection".into(),
        model: moon_core::db::tuner::ticks::ModelSettings {
            latency_ms: 0.0,
            ..Default::default()
        },
        defaults: Vec::new(),
        keep_corridor: false,
    };
    let changes = answer(&[("SellPrice", "15")]);
    let defaults = HashMap::new();
    let cold = super::score_variant(sample.clone(), key.clone(), None, &defaults, &changes);
    let warm = super::score_variant(sample, key, Some(cold.cut.clone()), &defaults, &changes);
    for score in [cold, warm] {
        assert_eq!((score.n, score.open, score.cut.base_open), (5, 1, 1));
        assert_eq!(
            score.plan,
            HashMap::from([
                ((1, DealId::ReportUid(7)), (1.5, 15.0)),
                ((4, DealId::ReportUid(7)), (3.0, 15.0)),
                ((1, DealId::RecordId(7)), (1.5, 15.0)),
                ((1, DealId::RecordId(8)), (1.5, 15.0)),
            ])
        );
    }
}

/// Search hover text must wait with the card rather than claim a finished zero-fit sample.
#[test]
fn search_tooltips_wait_for_the_selected_tape_read() {
    use super::super::state::{TicksData, TicksState};
    let mut state = TicksState::default();
    // The scope's rows are on screen and judged once; a reload of the same scope reads the
    // tape again. (A first load, before any judgement, says it is loading instead:
    // `the_search_waits_for_the_selected_strategies_deals`.)
    state.publish(Ok(TicksData::default()), false);
    state.mark_rows_judged();
    state.tape_reading = true;
    for language in moon_core::config::Language::ALL {
        let _locale = crate::test_locale::force(language.code());
        assert_eq!(
            super::search_status_tip(&state).unwrap(),
            rust_i18n::t!("analytics.ticks.fetch_reading")
        );
    }
    let _locale = crate::test_locale::force("en");
    state.tape_reading = false;
    assert_eq!(
        super::search_status_tip(&state).unwrap(),
        "Too few fit deals: 0 of 20 — the search does not run"
    );
}

fn cells(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

fn answer(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

fn keys(names: &[&str]) -> Vec<String> {
    names.iter().map(|k| (*k).to_string()).collect()
}

/// "Search" on `UseTakeProfit`: the switch lands, and so does the `TakeProfit` the answer
/// completed for it — Save would otherwise write the switch with no per cent behind it — while
/// every cell the search did not vary stays.
#[test]
fn a_search_of_one_field_lands_the_values_it_completed() {
    let mut v1 = cells(&[("SellPrice", "1.5"), ("StopLoss", "-3")]);
    land_answer(
        &mut v1,
        &keys(&["UseTakeProfit"]),
        &answer(&[("TakeProfit", "1"), ("UseTakeProfit", "YES")]),
    );
    assert_eq!(
        v1,
        cells(&[
            ("SellPrice", "1.5"),
            ("StopLoss", "-3"),
            ("UseTakeProfit", "YES"),
            ("TakeProfit", "1"),
        ])
    );
}

/// A searched field is searched anew from the strategies (LinKvo, 2026-09-25): an answer that
/// leaves it at the strategies' own value empties its cell, whatever В1 had put there.
#[test]
fn a_searched_field_left_at_the_strategy_empties_its_cell() {
    let mut v1 = cells(&[("SellPrice", "1.5")]);
    land_answer(&mut v1, &keys(&["SellPrice"]), &[]);
    assert!(v1.is_empty(), "{v1:?}");
}

/// "Search all" replaces every searched cell by its answer and leaves the cells it did not
/// search as they were.
#[test]
fn a_search_of_every_ticked_field_replaces_them_and_keeps_the_rest() {
    let mut v1 = cells(&[
        ("SellPrice", "1.5"),
        ("StopLoss", "-3"),
        ("MaxModifier", "5"),
    ]);
    land_answer(
        &mut v1,
        &keys(&["SellPrice", "StopLoss"]),
        &answer(&[("SellPrice", "2")]),
    );
    assert_eq!(v1, cells(&[("SellPrice", "2"), ("MaxModifier", "5")]));
}

/// The search buttons wait for the selected strategies' deals: until the scope's rows are
/// published and judged by their tape stage there is no sample, and "too few" cannot say so
/// yet, so the tooltip says they are loading — and a selection change brings that back.
/// Breaks when the loading check leaves the tip, and with it the buttons' gate.
#[test]
fn the_search_waits_for_the_selected_strategies_deals() {
    let _locale = crate::test_locale::force("en");
    let loading = rust_i18n::t!("analytics.ticks.pick.loading").to_string();
    let mut state = super::super::state::TicksState::default();
    assert_eq!(super::search_status_tip(&state), Some(loading.clone()));
    state.publish(Ok(super::super::state::TicksData::default()), false);
    assert_eq!(
        super::search_status_tip(&state),
        Some(loading.clone()),
        "published, not judged"
    );
    state.mark_rows_judged();
    assert_ne!(super::search_status_tip(&state), Some(loading.clone()));
    state.invalidate();
    assert_eq!(
        super::search_status_tip(&state),
        Some(loading.clone()),
        "another selection"
    );
    state.publish(Err(moon_core::db::ReadFail::NotReady), false);
    assert_ne!(
        super::search_status_tip(&state),
        Some(loading),
        "a failed read is not loading"
    );
    let cfg = include_str!("../cfg.rs");
    assert!(cfg.contains("all_enabled: loaded && !running && !too_few,"));
}
