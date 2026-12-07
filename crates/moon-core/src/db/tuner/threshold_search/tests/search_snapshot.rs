//! Disabled-by-default report snapshot checks for the threshold-search model.

use super::super::FIELDS;
use moon_tape_model::threshold_search::bench_api::{
    bench_snapshot, check_snapshot, report_snapshot_holdout,
};

/// Load a real report snapshot named by `MOON_TUNER_BENCH_DB`, or `None` when unset.
///
/// Ordered through the production rule, so a fixture taken from a real report is shaped exactly
/// as the scan would hand it over — including for the train/holdout split, which is meaningless
/// on an arbitrarily ordered sample.
fn from_snapshot() -> Option<(Vec<f64>, Vec<Vec<f64>>)> {
    let path = std::env::var("MOON_TUNER_BENCH_DB").ok()?;
    let conn =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()?;
    let nf = FIELDS.len();
    let cols = FIELDS
        .iter()
        .map(|s| crate::db::tuner::comment_field::raw_column_sql(s.col))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT {cols}, COALESCE(profitbtc,0), COALESCE(closedate,0) \
         FROM orders_rep WHERE closedate > 0"
    );
    let mut stmt = conn.prepare(&sql).ok()?;
    let mut rows = stmt.query([]).ok()?;
    let mut profits = Vec::new();
    let mut closes = Vec::new();
    let mut vals = vec![Vec::new(); nf];
    while let Some(r) = rows.next().ok()? {
        profits.push(r.get::<_, f64>(nf).ok()?);
        closes.push(r.get::<_, i64>(nf + 1).ok()?);
        for (fi, col) in vals.iter_mut().enumerate() {
            let v = r.get::<_, Option<f64>>(fi).ok()?;
            col.push(super::super::effective_field_value(FIELDS[fi].class, v));
        }
    }
    let order = super::super::chronological_order(&closes, &profits, &vals);
    let sorted = vals
        .iter()
        .map(|col| order.iter().map(|t| col[*t]).collect())
        .collect();
    Some((order.iter().map(|t| profits[*t]).collect(), sorted))
}

/// An opt-in real report snapshot must produce the same answer through both implementations.
#[test]
#[ignore]
fn fast_search_matches_the_reference_on_the_real_snapshot() {
    // The strongest available oracle, but it needs a report snapshot and takes minutes against
    // the reference implementation, so it stays opt-in:
    // `MOON_TUNER_BENCH_DB=<snapshot> cargo test -p moon-core threshold_search -- --ignored`
    let Some((profits, vals)) = from_snapshot() else {
        panic!("MOON_TUNER_BENCH_DB must name a report snapshot for this test");
    };
    check_snapshot(profits, vals);
}

/// Print what a split search actually reports on a real report, at several train shares.
///
/// A DIAGNOSTIC, not a check: it asserts only that the split leaves both sides populated, and
/// exists so the gap between the fitted and the held-back figures can be read off real data
/// rather than guessed at. Run with:
/// `MOON_TUNER_BENCH_DB=<snapshot> cargo test -p moon-core threshold_search -- --ignored --nocapture`
#[test]
#[ignore]
fn report_holdout_on_the_real_snapshot() {
    let Some((profits, vals)) = from_snapshot() else {
        panic!("MOON_TUNER_BENCH_DB must name a report snapshot for this diagnostic");
    };
    report_snapshot_holdout(profits, vals);
}

/// Benchmark the optimizer against the reference across sample sizes and quantile depths.
///
/// Ignored by default so `cargo test --workspace` in CI never pays for it. Run with:
/// `cargo test -p moon-core threshold_search -- --ignored --nocapture`
/// Set `MOON_TUNER_BENCH_DB` to a report snapshot to add the real-data rows.
#[test]
#[ignore]
fn bench_threshold_search() {
    bench_snapshot(from_snapshot);
}
