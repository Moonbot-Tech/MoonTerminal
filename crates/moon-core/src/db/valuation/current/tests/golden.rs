//! Current-mode reader output frozen against an isolated, thread-local rate snapshot.

#[path = "../../../../../tests/report_golden/healthy.rs"]
mod healthy;
#[path = "../../../test_support/valued_golden.rs"]
mod valued;

use std::sync::Arc;

use rusqlite::Connection;

use super::{NOW_MS, snapshot};
use crate::db::analytics::{Query, summary_on};
use crate::db::valuation::ValuationMode;
use crate::db::{ReportAxis, ReportFilter, RowScope, query_totals};

/// Capture Report and Analytics Current-mode figures without publishing into another test's state.
#[test]
fn report_outputs_match_pre_extraction_baseline_current() {
    let conn = Connection::open_in_memory().expect("open current replica fixture");
    valued::seed_report(&conn, &healthy::TRADES);
    let previous = super::super::PINNED_RATES.with(|slot| {
        slot.borrow_mut()
            .replace((Arc::new(snapshot(&[(8, 3.0, 0)], &[])), NOW_MS))
    });
    let _rates = super::super::RatePin {
        previous,
        _not_send: std::marker::PhantomData,
    };
    let from = healthy::DAY - 86_400;
    let to = healthy::DAY + 86_400;
    let axis = ReportAxis::from_measured(Default::default(), chrono_tz::UTC);
    let totals = query_totals(
        &conn,
        &ReportFilter {
            core_uids: vec![1],
            date_from: Some(from),
            date_to: Some(to - 1),
            rows: RowScope::Closed,
            axis: axis.clone(),
            valuation: ValuationMode::Current,
            ..Default::default()
        },
    )
    .expect("read current report totals");
    let coverage = totals.quotes.valuation.as_ref().expect("current coverage");
    assert_eq!(coverage.valued_orders, 4);
    assert_eq!(
        coverage.usdt.as_ref().expect("current USDT total").profit,
        18.0
    );
    valued::check_golden("report_current.txt", &format!("{totals:#?}\n"));
    let summary = summary_on(
        &conn,
        &Query {
            from,
            to,
            axis,
            cores: vec![1],
            valuation: ValuationMode::Current,
            prefer_usdt: true,
            ..Default::default()
        },
        false,
        true,
    )
    .expect("read current Analytics summary");
    let stats = &summary.data().expect("comparable summary").cur;
    assert_eq!((stats.n, stats.profit), (4, 18.0));
    valued::check_golden("analytics_current.txt", &format!("{summary:#?}\n"));
    valued::finish_goldens();
}
