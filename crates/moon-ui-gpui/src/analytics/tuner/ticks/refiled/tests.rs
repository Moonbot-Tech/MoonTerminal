// Not `super::*`: the parent's `gpui::*` brings gpui's own `test` attribute, which `#[test]` would
// then name, and it expands into itself.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::super::state::{DealRow, RowAddress, TapeStatus, TicksData, TicksState};
use super::{Admission, FilingChanges, ReplayCarry, SamplePolicy};
use moon_core::db::tuner::ticks::{Deal, Deltas};
use moon_core::market::trade_replay::TickStatus;
use moon_core::venue::{Brand, MarketKind, Venue};

fn deal(uid: i64) -> Deal {
    Deal {
        report_uid: uid,
        record_id: 0,
        core_uid: 1,
        core_name: String::new(),
        strategy_id: 1,
        kind: "Spread".into(),
        coin: "PONS".into(),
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

fn row(uid: i64, market: &str, tape: TapeStatus) -> DealRow {
    DealRow {
        deal: deal(uid),
        tape,
        verdict: None,
        address: Some(Arc::new(RowAddress {
            core_uid: 1,
            venue: Some(Venue {
                brand: Brand::Bybit,
                kind: MarketKind::Futures,
            }),
            exchange_key: "2:00000000".into(),
            market: market.into(),
            btc_market: None,
            tick_value: moon_core::market::trade_replay::venue_caps::TickValue::Base,
        })),
        ticks: None,
        entry_line: None,
        held: None,
    }
}

/// Build the indexed publication that a real stage B receives from the previous load.
fn carry(
    rows: impl IntoIterator<Item = DealRow>,
    changes: FilingChanges,
    now_ms: i64,
) -> ReplayCarry {
    let mut previous = TicksData {
        rows: rows.into_iter().collect(),
        retained_min_s: 60,
        ..Default::default()
    };
    previous.rebuild_row_index();
    ReplayCarry::new(
        Some(Arc::new(previous)),
        Arc::default(),
        changes,
        Default::default(),
        SamplePolicy::current(),
        Admission::at(60, now_ms),
        false,
    )
}

/// Run the local-write cases through the same lookup that supplies replay inputs to the card.
fn kept_after_local_writes(
    judged: &HashMap<i64, DealRow>,
    refiled: &HashSet<(String, String)>,
    now_ms: i64,
) -> HashSet<i64> {
    let mut reuse = carry(
        judged.values().cloned(),
        FilingChanges {
            markets: refiled.clone(),
            ..Default::default()
        },
        now_ms,
    );
    judged
        .values()
        .filter_map(|row| {
            reuse
                .lookup(&row.deal, row.address.as_deref())
                .map(|r| r.deal.report_uid)
        })
        .collect()
}

/// The venue's prints for PONS landed after its row was refused as unservable: that row is read
/// again; a refused row of another market, a covered row and a walk's refusal of the same market
/// are carried as they were.
#[test]
fn a_refused_row_whose_market_gained_prints_is_not_carried() {
    let judged: HashMap<i64, DealRow> = [
        row(1, "PONSUSDT", TapeStatus::Refused(TickStatus::NoRoute)),
        row(2, "MRVLUSDT", TapeStatus::Refused(TickStatus::NoRoute)),
        row(3, "PONSUSDT", TapeStatus::Covered),
        row(4, "PONSUSDT", TapeStatus::Refused(TickStatus::Failed)),
    ]
    .into_iter()
    .map(|r| (r.deal.report_uid, r))
    .collect();
    let refiled: HashSet<(String, String)> =
        [("2:00000000".to_string(), "PONSUSDT".to_string())].into();
    let kept = kept_after_local_writes(&judged, &refiled, 3000);
    assert!(!kept.contains(&1));
    assert!(kept.contains(&2));
    assert!(kept.contains(&3));
    // A refusal the venue's walk gave is the fetch job's to retry, not the store's to lift.
    assert!(kept.contains(&4));
}

/// Carrying a wait forever skips the reload's tape stage and never re-arms autoload after publication.
#[test]
fn archive_wait_expires_without_a_market_write() {
    let judged = HashMap::from([
        (
            1,
            row(
                1,
                "XALPHAUSDT",
                TapeStatus::Refused(TickStatus::ArchivePending { retry_at_ms: 5000 }),
            ),
        ),
        (
            2,
            row(2, "XALPHAPERP", TapeStatus::Refused(TickStatus::NoRoute)),
        ),
    ]);
    let no_writes = HashSet::new();
    assert_eq!(kept_after_local_writes(&judged, &no_writes, 4999).len(), 2);
    let newly_filed = HashSet::from([("2:00000000".into(), "XALPHAUSDT".into())]);
    let refreshed = kept_after_local_writes(&judged, &newly_filed, 4999);
    assert!(
        !refreshed.contains(&1),
        "new tape lifts a publication wait before its deadline"
    );
    assert!(
        refreshed.contains(&2),
        "another market's tape cannot lift NoRoute"
    );
    let due = kept_after_local_writes(&judged, &no_writes, 5000);
    assert!(!due.contains(&1));
    assert!(due.contains(&2));
}

/// A station import can extend a covered row, but must not replay all other markets and venues.
#[test]
fn station_tails_replay_only_the_matching_exchange_and_market() {
    let mut rows = [
        row(1, "XALPHA", TapeStatus::Covered),
        row(2, "XALPHA", TapeStatus::Refused(TickStatus::NoRoute)),
        row(3, "XBETA", TapeStatus::Covered),
        row(4, "XALPHA", TapeStatus::Covered),
        row(5, "XBETA", TapeStatus::Refused(TickStatus::Failed)),
    ];
    Arc::make_mut(rows[3].address.as_mut().unwrap()).exchange_key = "EX-OTHER".into();
    let station = ("2:00000000".to_string(), "XALPHA".to_string());
    let local = ("2:00000000".to_string(), "XBETA".to_string());
    let changes = FilingChanges {
        revision: 12,
        markets: HashSet::from([station.clone(), local]),
        station: HashSet::from([station]),
    };
    let mut reuse = carry(rows.iter().cloned(), changes, 3000);
    let replay: Vec<_> = rows
        .iter()
        .filter(|row| reuse.lookup(&row.deal, row.address.as_deref()).is_none())
        .map(|row| row.deal.report_uid)
        .collect();
    assert_eq!(replay, [1, 2]);
}

/// A revision acknowledged before a cancelled load must still warn the user on Save. Keeping
/// unrelated model judgements permits selective replay on the replacement load.
#[test]
fn a_station_recheck_stays_pending_until_the_rows_are_judged() {
    let mut state = TicksState::default();
    let model = Default::default();
    state.judged_under = Some(model);
    state.tape_rev = 17;
    state.acknowledge_station_tape(0, 3);
    assert!(!state.rows_unjudged(), "a refusal wake has no new tape");
    state.acknowledge_station_tape(1, 4);
    state.acknowledge_station_tape(1, 5);
    assert!(state.rows_unjudged());
    assert_eq!(
        state.tape_rev, 17,
        "a wake must not consume unexamined filings"
    );
    assert_eq!(state.judged_under, Some(model));
    state.mark_rows_judged();
    assert!(!state.rows_unjudged());
}

/// A report correction or a changed market resolution must never borrow a stale replay by uid.
#[test]
fn a_reused_report_uid_must_still_match_its_deal_and_market() {
    let previous = row(9, "XALPHA", TapeStatus::Covered);
    let mut reuse = carry([previous.clone()], FilingChanges::default(), 3000);
    let address = previous.address.as_deref().unwrap();
    assert!(reuse.lookup(&previous.deal, Some(address)).is_some());
    let mut changed = address.clone();
    changed.exchange_key = "EX-NEW".into();
    assert!(reuse.lookup(&previous.deal, Some(&changed)).is_none());
    assert!(reuse.lookup(&previous.deal, None).is_none());
    let mut corrected = previous.deal.clone();
    corrected.is_short = !corrected.is_short;
    assert!(reuse.lookup(&corrected, Some(address)).is_none());
    let mut reason = previous.deal.clone();
    reason.sell_reason = "StopLoss".into();
    assert!(reuse.lookup(&reason, Some(address)).is_none());
}

/// A prepared MoonHook's placed depth can differ from its report. Only a change to the latter
/// requires a fresh judgement when a station files tape on another market.
#[test]
fn a_prepared_hook_reuses_the_original_report_depth() {
    let mut previous = row(9, "XALPHA", TapeStatus::Covered);
    previous.deal.kind = "MoonHook".into();
    previous.deal.hook_depth_pct = Some(2.0);
    previous.deal.hook_stated_take_pct = Some(1.0);
    let mut reported = previous.deal.clone();
    reported.hook_depth_pct = Some(3.0);
    let mut reuse = carry([previous.clone()], FilingChanges::default(), 3000);
    let data = Arc::make_mut(reuse.previous.as_mut().unwrap());
    data.report_hook_depths = Arc::new(HashMap::from([(reported.key(), 3.0)]));
    assert_eq!(data.replay_input(&previous).hook_depth_pct, Some(3.0));
    let address = previous.address.as_deref();
    assert_eq!(
        reuse
            .lookup(&reported, address)
            .unwrap()
            .deal
            .hook_depth_pct,
        Some(2.0)
    );
    reported.hook_depth_pct = Some(4.0);
    assert!(reuse.lookup(&reported, address).is_none());
    reported.hook_depth_pct = None;
    assert!(reuse.lookup(&reported, address).is_none());
}

/// A memory eviction is stable on a station refresh of the same table. A narrower scope can
/// retain more prints, and a relaxed tail threshold admits previously ineligible rows.
#[test]
fn only_an_unchanged_scope_and_floor_can_reuse_a_capped_trade() {
    use moon_core::db::tuner::ticks::{
        Verdict,
        verify::{EntryFinding, ExitFinding},
    };
    let mut capped = row(10, "XALPHA", TapeStatus::Covered);
    capped.held = Some((60_000, 60_000));
    capped.verdict = Some(Verdict {
        entry: Some(true),
        exit: Some(true),
        entry_dev_pct: None,
        exit_dev_pct: None,
        fill: None,
        exit_kind: None,
        line_points: None,
        entry_finding: EntryFinding::Hit,
        exit_finding: ExitFinding::Hit,
        fill_clock_ms: None,
        rules: Default::default(),
        stop: Default::default(),
        ticker_phase: None,
    });
    let mut newly_fit = capped.clone();
    newly_fit.deal.report_uid = 11;
    newly_fit.held = Some((60_000, 30_000));
    let mut reuse = carry(
        [capped.clone(), newly_fit.clone()],
        FilingChanges::default(),
        3000,
    );
    assert!(
        reuse
            .lookup(&capped.deal, capped.address.as_deref())
            .is_none()
    );
    reuse.same_scope = true;
    assert!(
        reuse
            .lookup(&capped.deal, capped.address.as_deref())
            .is_some()
    );
    reuse.admission = Admission::at(20, 3000);
    assert!(newly_fit.fit_with(&reuse.admission));
    assert!(
        reuse
            .lookup(&newly_fit.deal, newly_fit.address.as_deref())
            .is_none()
    );
}
