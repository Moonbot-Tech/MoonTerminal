//! Report reads for opt-in field-set composition diagnostics.

use super::super::FIELDS;
use moon_tape_model::threshold_search::bench_api::{
    Scope, bench_usize, report_aggregate, report_pinned, report_spread,
};

/// The largest strategy+core scopes in the snapshot, biggest first.
///
/// Args:
///     want: How many scopes to return.
///     min_trades: Smallest scope worth reporting on.
///
/// Returns:
///     One [`Scope`] per strategy+core pair, or an empty vector when no snapshot was named.
fn snapshot_scopes(want: usize, min_trades: usize) -> Vec<Scope> {
    let Ok(path) = std::env::var("MOON_TUNER_BENCH_DB") else {
        return Vec::new();
    };
    let Ok(conn) =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return Vec::new();
    };
    let mut pick = conn
        .prepare(
            "SELECT strategyid, core_uid, COUNT(*) n FROM orders_rep \
             WHERE closedate > 0 AND COALESCE(deleted,0) = 0 AND COALESCE(emulator,0) = 0 \
             GROUP BY strategyid, core_uid HAVING n >= ?1 \
             ORDER BY n DESC, strategyid, core_uid LIMIT ?2",
        )
        .expect("the snapshot must carry orders_rep");
    let picked: Vec<(i64, i64, usize)> = pick
        .query_map(rusqlite::params![min_trades as i64, want as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as usize))
        })
        .expect("scope query")
        .filter_map(Result::ok)
        .collect();

    let nf = FIELDS.len();
    let cols = FIELDS
        .iter()
        .map(|s| crate::db::tuner::comment_field::raw_column_sql(s.col))
        .collect::<Vec<_>>()
        .join(", ");
    // The SAME row predicates as the pick above and as the running window's defaults. Without
    // them this measured a row set the product never scans: on the author's own replica every
    // scope but two was entirely emulated or deleted trades, so the unfiltered query answered
    // with thousands of rows that `suggest` would never see.
    let sql = format!(
        "SELECT {cols}, COALESCE(profitbtc,0), COALESCE(closedate,0) FROM orders_rep \
         WHERE closedate > 0 AND COALESCE(deleted,0) = 0 AND COALESCE(emulator,0) = 0 \
         AND strategyid = ?1 AND core_uid = ?2"
    );
    let mut stmt = conn.prepare(&sql).expect("scope rows");
    picked
        .into_iter()
        .map(|(sid, core, n)| {
            let mut rows = stmt
                .query(rusqlite::params![sid, core])
                .expect("scope rows");
            let (mut profits, mut closes) = (Vec::new(), Vec::new());
            let mut vals = vec![Vec::new(); nf];
            while let Some(r) = rows.next().expect("scope row") {
                profits.push(r.get::<_, f64>(nf).expect("profit"));
                closes.push(r.get::<_, i64>(nf + 1).expect("closedate"));
                for (fi, col) in vals.iter_mut().enumerate() {
                    let v = r.get::<_, Option<f64>>(fi).expect("field");
                    col.push(super::super::effective_field_value(FIELDS[fi].class, v));
                }
            }
            let order = super::super::chronological_order(&closes, &profits, &vals);
            let gather = |c: &[f64]| order.iter().map(|t| c[*t]).collect::<Vec<f64>>();
            Scope {
                strategy_id: sid,
                core_uid: core,
                label: format!("strategy {sid} core {core} ({n} trades)"),
                profits: gather(&profits),
                vals: vals.iter().map(|c| gather(c)).collect(),
                closes: order.iter().map(|t| closes[*t]).collect(),
            }
        })
        .collect()
}

/// Measure composition against all-fields joint search on raw-USDT rows from a REAL report.
///
/// Opt-in, because it needs a snapshot and takes minutes:
/// `MOON_TUNER_BENCH_DB=<snapshot> cargo test -p moon-core compose -- --ignored --nocapture`
///
/// This controlled diagnostic evaluates every exact strategy+core pair separately. It
/// intentionally does not reconstruct the Analytics window's period, side, emulator, deleted,
/// liquidation, or Percent-metric filters. Its output measures the selector on the snapshot, not
/// the exact row set of an arbitrary saved UI view.
///
/// The selected profits remain a diagnostic: the fold count and cut points are a judgement call,
/// and freezing today's answer into a threshold would make an evolving snapshot fail spuriously.
/// The harness still asserts that the requested number of separate scopes exists, so a grouping
/// regression cannot silently replace the requested comparison with a shorter printed report.
#[test]
#[ignore]
fn composition_against_all_fields_on_a_real_snapshot() {
    let want = bench_usize("MOON_TUNER_BENCH_SCOPES", 4).max(1);
    let min_trades = bench_usize("MOON_TUNER_BENCH_MIN_TRADES", 600);
    let scopes = snapshot_scopes(want, min_trades);
    assert_eq!(
        scopes.len(),
        want,
        "MOON_TUNER_BENCH_DB must hold {want} separate strategy+core scopes worth tuning"
    );
    report_aggregate(scopes);
}

/// Signed integer override for the pinned-scope diagnostic.
///
/// Strategy identifiers are hashes and routinely negative, so the unsigned reader above cannot
/// carry one. An absent or unparseable value answers `None`, which the diagnostic reports as a
/// missing scope rather than silently benchmarking a different one.
///
/// Args:
///     name: Environment variable to read.
///
/// Returns:
///     The parsed identifier, or `None`.
fn bench_i64(name: &str) -> Option<i64> {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok())
}

/// Load ONE exact strategy+core scope, filtered the way the running window filters it.
///
/// The scope query mirrors `analytics::Query`'s own row predicates for the app defaults — closed
/// trades only, `deleted = 0`, real trades only (`emulator = 0`) — and reads `profitbtc`, which
/// is what `unified_from_mode` projects as `pnl` under `ProjectionMode::Native`. Without those
/// predicates the diagnostic measures a row set the product never scans.
///
/// Args:
///     strategy_id: Stable strategy identifier.
///     core_uid: Stable core identifier.
///
/// Returns:
///     The chronologically ordered scope, or `None` when no snapshot was named.
fn pinned_scope(strategy_id: i64, core_uid: i64) -> Option<Scope> {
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
        "SELECT {cols}, COALESCE(profitbtc,0), COALESCE(closedate,0) FROM orders_rep \
         WHERE closedate > 0 AND COALESCE(deleted,0) = 0 AND COALESCE(emulator,0) = 0 \
         AND strategyid = ?1 AND core_uid = ?2"
    );
    let mut stmt = conn.prepare(&sql).expect("scope rows");
    let mut rows = stmt
        .query(rusqlite::params![strategy_id, core_uid])
        .expect("scope rows");
    let (mut profits, mut closes) = (Vec::new(), Vec::new());
    let mut vals = vec![Vec::new(); nf];
    while let Some(r) = rows.next().expect("scope row") {
        profits.push(r.get::<_, f64>(nf).expect("profit"));
        closes.push(r.get::<_, i64>(nf + 1).expect("closedate"));
        for (fi, col) in vals.iter_mut().enumerate() {
            let v = r.get::<_, Option<f64>>(fi).expect("field");
            col.push(super::super::effective_field_value(FIELDS[fi].class, v));
        }
    }
    let n = profits.len();
    let order = super::super::chronological_order(&closes, &profits, &vals);
    let gather = |c: &[f64]| order.iter().map(|t| c[*t]).collect::<Vec<f64>>();
    Some(Scope {
        strategy_id,
        core_uid,
        label: format!("strategy {strategy_id} core {core_uid} ({n} trades)"),
        profits: gather(&profits),
        vals: vals.iter().map(|c| gather(c)).collect(),
        closes: order.iter().map(|t| closes[*t]).collect(),
    })
}

/// Reproduce ONE user-reported scope on both paths: the plain threshold search and composition.
///
/// Opt-in, because it needs a real snapshot and takes minutes:
/// `MOON_TUNER_BENCH_DB=<snapshot> MOON_TUNER_BENCH_STRATEGY=<id> MOON_TUNER_BENCH_CORE=<uid>
/// cargo test -p moon-core pinned_scope -- --ignored --nocapture`
///
/// The point of a PINNED scope, next to the aggregate diagnostic above, is that a report from the
/// running window names one strategy on one core. Comparing against the snapshot's largest scopes
/// answers a different question, and a selector regression that only shows up on the scope a user
/// actually tunes would never appear in that aggregate.
///
/// The comparison itself is PRINTED, never asserted, exactly as in the aggregate diagnostic above:
/// the fold count and cut points are a judgement call, and freezing today's profits into a
/// threshold would make an evolving snapshot fail spuriously. It is therefore not a behavioural
/// oracle and pins no breakage — it would pass against any selector. The one assertion it does
/// carry is the fixture guard: a pinned scope that resolved to zero rows would print an empty
/// report that reads exactly like a run in which composition found nothing.
#[test]
#[ignore]
fn a_pinned_scope_compares_composition_against_the_plain_search() {
    let (Some(strategy_id), Some(core_uid)) = (
        bench_i64("MOON_TUNER_BENCH_STRATEGY"),
        bench_i64("MOON_TUNER_BENCH_CORE"),
    ) else {
        println!("[x] MOON_TUNER_BENCH_STRATEGY / MOON_TUNER_BENCH_CORE unset - nothing pinned");
        return;
    };
    let Some(scope) = pinned_scope(strategy_id, core_uid) else {
        println!("[x] MOON_TUNER_BENCH_DB unset - the pinned diagnostic needs a snapshot");
        return;
    };
    assert!(
        !scope.profits.is_empty(),
        "the pinned scope must hold trades - check the strategy and core identifiers"
    );
    report_pinned(scope);
}

/// How stable is ONE plain-search answer? Re-run the all-fields path across several base seeds.
///
/// Opt-in, and cheap next to composition — a plain search is one fan-out, not thousands:
/// `MOON_TUNER_BENCH_DB=<snapshot> MOON_TUNER_BENCH_STRATEGY=<id> MOON_TUNER_BENCH_CORE=<uid>
/// cargo test -p moon-core plain_search_spread -- --ignored --nocapture`
///
/// This exists to keep a single plain-search figure from being read as a target. The plain search
/// maximizes IN-SAMPLE profit over a hundred thousand random restarts and reports whatever the
/// winning restart happens to earn on the holdout; that held-out number was never optimized for
/// and never averaged, so two seeds over the same rows can disagree by more than any selector
/// change. Composition's answer has to be judged against that SPREAD, not against one draw of it.
///
/// Prints, never asserts, and deliberately carries no oracle at all: the spread is a property of
/// the snapshot rather than of any selector, so it pins no breakage and would pass against any
/// version of this code. Read it as the measuring stick the other numbers are judged against.
#[test]
#[ignore]
fn a_plain_search_spread_shows_how_much_one_seed_decides() {
    let (Some(strategy_id), Some(core_uid)) = (
        bench_i64("MOON_TUNER_BENCH_STRATEGY"),
        bench_i64("MOON_TUNER_BENCH_CORE"),
    ) else {
        println!("[x] MOON_TUNER_BENCH_STRATEGY / MOON_TUNER_BENCH_CORE unset - nothing pinned");
        return;
    };
    let Some(scope) = pinned_scope(strategy_id, core_uid) else {
        println!("[x] MOON_TUNER_BENCH_DB unset - the spread diagnostic needs a snapshot");
        return;
    };
    report_spread(scope);
}
