//! Pane selection, popup targets and late replies across a change of core.

use super::super::record_target;
use super::super::state::{
    DealId, DealKey, DealRow, RowAddress, TapeStatus, TicksData, TicksState,
};
use crate::trade_window::open_record::RecordKey;
use moon_core::db::analytics::Query;
use std::sync::Arc;

const FIRST: DealKey = (1, DealId::ReportUid(7));
const SECOND: DealKey = (2, DealId::ReportUid(7));

/// Every core has report uid 7, with its own coin and market.
fn snapshot(cores: &[u64]) -> TicksData {
    let rows: Vec<_> = cores
        .iter()
        .map(|&core| {
            let mut deal = crate::test_support::fixtures::deals(1).pop().unwrap();
            deal.core_uid = core;
            deal.report_uid = 7;
            deal.coin = format!("X{core}");
            DealRow {
                deal,
                tape: TapeStatus::Missing,
                address: Some(Arc::new(RowAddress {
                    core_uid: core,
                    venue: None,
                    exchange_key: "UNIT_01".into(),
                    market: format!("X{core}USDT"),
                    btc_market: None,
                    tick_value: moon_core::market::trade_replay::venue_caps::TickValue::Base,
                })),
                verdict: None,
                ticks: None,
                entry_line: None,
                held: None,
            }
        })
        .collect();
    TicksData {
        rows: rows.into(),
        ..Default::default()
    }
}

/// Both openers resolve the clicked core, even when the first row has the same uid.
#[test]
fn popup_and_pane_resolve_the_selected_core_in_the_published_scope() {
    let mut state = TicksState::default();
    state.publish(Ok(snapshot(&[1, 2])), false);
    state.loaded_period = Some((10, 20));
    let mut query = Query {
        from: 30,
        to: 40,
        cores: vec![1, 2],
        ..Default::default()
    };
    assert!(!state.trade.select(FIRST));
    state.trade.open = true;
    assert!(state.trade.select(FIRST));
    assert!(state.trade.select(SECOND));
    assert!(!state.trade.select(SECOND));
    let key = state.trade.selected.unwrap();
    assert_eq!(state.trade_row(key).unwrap().deal.coin, "X2");
    let target = record_target(&state, key, &query).unwrap();
    assert_eq!((target.core, target.record), (2, RecordKey::ReportUid(7)));
    assert_eq!(target.coin, "X2");
    assert_eq!(target.market, "X2USDT");
    assert_eq!(target.filter.core_uids, [2]);
    assert_eq!(target.filter.date_from, Some(10));
    assert_eq!(target.filter.date_to, Some(20));
    query.cores = vec![1];
    assert!(record_target(&state, key, &query).is_none());
    query.cores.clear();
    assert!(record_target(&state, key, &query).is_some());
}

/// A report uid and a replica record with the same number address different trades.
/// Two rows without report uids must each resolve by their own nonzero record.
#[test]
fn missing_report_numbers_use_the_replica_record_without_aliasing_report_ids() {
    let mut state = TicksState::default();
    let mut data = snapshot(&[1, 1, 1, 1]);
    for (i, record) in [(1, 7), (2, 8), (3, 0)] {
        let deal = &mut data.rows[i].deal;
        deal.report_uid = 0;
        deal.record_id = record;
    }
    state.publish(Ok(data), false);
    state.trade.open = true;
    let query = Query::default();
    assert!(state.trade.select(FIRST));
    assert_eq!(
        record_target(&state, FIRST, &query).unwrap().record,
        RecordKey::ReportUid(7)
    );
    for record in [7, 8] {
        let key = (1, DealId::RecordId(record));
        assert!(state.trade.select(key));
        let target = record_target(&state, key, &query).unwrap();
        assert_eq!(
            (target.core, target.record),
            (1, RecordKey::RecordId(record))
        );
    }
    assert!(record_target(&state, (1, DealId::RecordId(0)), &query).is_none());
    assert!(record_target(&state, (1, DealId::ReportUid(0)), &query).is_none());
}

/// A reordered read preserves the selected deal. Losing that deal retires both pending
/// replies, even if the remaining core still has a report of the same number.
#[test]
fn losing_the_selected_core_retires_its_resolve_and_overlay() {
    let mut state = TicksState::default();
    state.publish(Ok(snapshot(&[1, 2])), false);
    state.trade.open = true;
    assert!(state.trade.select(SECOND));
    let pending = (state.trade.seq, state.trade.model_seq);
    state.publish(Ok(snapshot(&[2, 1])), false);
    assert_eq!(state.trade.selected, Some(SECOND));
    assert_eq!((state.trade.seq, state.trade.model_seq), pending);
    state.publish(Ok(snapshot(&[1])), false);
    assert!(state.trade.open);
    assert_eq!(state.trade.selected, None);
    assert_ne!(state.trade.seq, pending.0);
    assert_ne!(state.trade.model_seq, pending.1);
    assert!(record_target(&state, SECOND, &Query::default()).is_none());
    assert!(record_target(&state, FIRST, &Query::default()).is_some());
}

/// An offline core's report can remain in the replica after its market disappears.
#[test]
fn losing_the_market_address_drops_the_old_chart_even_if_the_row_remains() {
    let mut state = TicksState::default();
    state.publish(Ok(snapshot(&[1, 2])), false);
    state.trade.open = true;
    assert!(state.trade.select(SECOND));
    let mut data = snapshot(&[1, 2]);
    data.rows[1].address = None;
    data.rows[1].tape = TapeStatus::NoAddress;
    state.publish(Ok(data), false);
    assert_eq!(state.trade.selected, None);
    assert!(record_target(&state, SECOND, &Query::default()).is_none());
    assert!(record_target(&state, FIRST, &Query::default()).is_some());
}

/// A corrected trade can keep both its core and report number. Retire replies that
/// would otherwise attach the old market, price or timestamps to its replacement.
#[test]
fn correcting_a_selected_trade_or_its_market_retires_the_pane() {
    let corrections: &[fn(&mut DealRow)] = &[
        |r| {
            Arc::make_mut(r.address.as_mut().unwrap())
                .exchange_key
                .push('2')
        },
        |r| Arc::make_mut(r.address.as_mut().unwrap()).market.push('2'),
        |r| r.deal.coin.push('2'),
        |r| r.deal.record_id += 1,
        |r| r.deal.buy_price += 1.0,
        |r| r.deal.sell_price += 1.0,
        |r| r.deal.buy_ms += 1,
        |r| r.deal.close_ms += 1,
        |r| r.deal.buy_set_ms = None,
    ];
    for (index, change) in corrections.iter().enumerate() {
        let mut state = TicksState::default();
        state.publish(Ok(snapshot(&[1, 2])), false);
        state.trade.open = true;
        assert!(state.trade.select(SECOND));
        let pending = (state.trade.seq, state.trade.model_seq);
        let mut data = snapshot(&[1, 2]);
        change(&mut data.rows[1]);
        state.publish(Ok(data), false);
        assert!(state.trade.open);
        assert_eq!(state.trade.selected, None, "correction {index}");
        assert_ne!(state.trade.seq, pending.0);
        assert_ne!(state.trade.model_seq, pending.1);
    }
}

/// Old rows stay on screen during a scope read. Neither a retained selection nor a
/// delayed click on those rows may start a lookup under the new scope.
#[test]
fn changing_scope_blocks_old_clicks_until_new_rows_arrive() {
    let mut state = TicksState::default();
    state.publish(Ok(snapshot(&[1, 2])), false);
    state.trade.open = true;
    assert!(state.trade.select(SECOND));
    state.invalidate_for_axis();
    assert_eq!(state.trade.selected, Some(SECOND));
    state.invalidate();
    assert!(state.data.data().is_some());
    assert!(state.trade.open);
    assert_eq!(state.trade.selected, None);
    assert!(state.trade_row(SECOND).is_none());
    assert!(record_target(&state, SECOND, &Query::default()).is_none());
    state.publish(Ok(snapshot(&[2])), false);
    assert!(state.trade_row(SECOND).is_some());
    assert_eq!(state.trade.selected, None);
}
