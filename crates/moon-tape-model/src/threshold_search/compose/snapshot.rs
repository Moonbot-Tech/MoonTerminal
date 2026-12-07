//! In-memory diagnostics for prepared snapshot scopes.

use super::*;
use crate::fields::{FIELDS, FieldClass};
use crate::metrics::Tally;
use crate::threshold_search::search::Columns;
use std::sync::Arc;
use std::time::Instant;

/// One exact strategy+core scope out of a real snapshot, in chronological order.
pub struct Scope {
    /// Stable strategy identifier from the snapshot.
    pub strategy_id: i64,
    /// Stable core identifier from the snapshot.
    pub core_uid: i64,
    /// Human-readable scope description.
    pub label: String,
    /// Chronologically ordered trade profits.
    pub profits: Vec<f64>,
    /// Chronologically ordered values for every tuner field.
    pub vals: Vec<Vec<f64>>,
    /// Chronologically ordered close timestamps.
    pub closes: Vec<i64>,
}

/// Measured result returned by one exact real-snapshot scope.
struct ScopeReport {
    /// Stable strategy identifier.
    strategy_id: i64,
    /// Stable core identifier.
    core_uid: i64,
    /// Holdout tally with no additional field ranges.
    no_filters: Tally,
    /// Holdout tally after admitting every searchable field.
    all_fields: Tally,
    /// Holdout tally of the selected composition.
    composed: Tally,
    /// Time spent inside composition alone, excluding controls and reporting.
    composition_seconds: f64,
}

/// Sum independent scope tallies for aggregate profit-factor reporting.
///
/// Args:
///     tallies: Scope-level chronological tallies.
///
/// Returns:
///     Summed counts, wins, profits, wins/losses, and honestly additive per-scope drawdowns.
fn sum_tallies<'a>(tallies: impl Iterator<Item = &'a Tally>) -> Tally {
    tallies.fold(Tally::default(), |mut total, tally| {
        total.n += tally.n;
        total.wins += tally.wins;
        total.profit += tally.profit;
        total.wsum += tally.wsum;
        total.lsum += tally.lsum;
        total.max_dd += tally.max_dd;
        total
    })
}

/// Positive integer override for the opt-in real-snapshot diagnostic.
///
/// Invalid or absent values use `default`, so an accidental shell value cannot turn a local
/// benchmark into an unbounded run.
///
/// Args:
///     name: Environment variable to read.
///     default: Value used when the variable is absent or invalid.
///
/// Returns:
///     Positive configured value or `default`.
pub fn bench_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

/// Per field, whether it occupies a Delta2/Delta3 slot.
fn slot_flags() -> Vec<bool> {
    FIELDS
        .iter()
        .map(|s| s.class == FieldClass::DeltaSlot)
        .collect()
}

/// Print the combined results of individually fitted snapshot scopes.
pub fn report_aggregate(scopes: Vec<Scope>) {
    let reports: Vec<ScopeReport> = scopes.into_iter().map(report_one_scope).collect();
    let no_filters = sum_tallies(reports.iter().map(|report| &report.no_filters));
    let all_fields = sum_tallies(reports.iter().map(|report| &report.all_fields));
    let composed = sum_tallies(reports.iter().map(|report| &report.composed));
    let ids: Vec<(i64, i64)> = reports
        .iter()
        .map(|report| (report.strategy_id, report.core_uid))
        .collect();
    println!("\n[aggregate] scopes {ids:?}");
    for (label, tally) in [
        ("no filter", &no_filters),
        ("all fields", &all_fields),
        ("composed", &composed),
    ] {
        println!(
            "[aggregate {label}] profit {:+.4}, trades {}, pf {:.4}, sum per-scope dd {:.4}",
            tally.profit,
            tally.n,
            tally.profit_factor(),
            tally.max_dd
        );
    }
    println!(
        "[aggregate timing] composition {:.2}s",
        reports
            .iter()
            .map(|report| report.composition_seconds)
            .sum::<f64>()
    );
}

/// Run no-filters, all-fields, and composition over one exact tuner scope.
///
/// Args:
///     scope: Chronological rows for one exact strategy+core pair.
///
/// Returns:
///     Holdout control/composition metrics and composition-only runtime for aggregation.
fn report_one_scope(scope: Scope) -> ScopeReport {
    let started = Instant::now();
    let Scope {
        strategy_id,
        core_uid,
        label,
        profits,
        vals,
        closes,
    } = scope;
    let total = profits.len();
    let cols = Arc::new(Columns { profits, vals });
    // Match the UI's "Search all" boundary: fields with nowhere to save a threshold remain
    // excluded unless a user explicitly enables them one by one.
    let locked: Vec<Option<(Option<f64>, Option<f64>)>> = FIELDS
        .iter()
        .map(|field| {
            if field.mapped() {
                None
            } else {
                Some((None, None))
            }
        })
        .collect();
    let ne = bench_usize("MOON_TUNER_BENCH_EDGES", 32)
        .clamp(super::super::EDGES_MIN, super::super::edges_max());
    let restarts = bench_usize("MOON_TUNER_BENCH_RESTARTS", 2_000)
        .clamp(super::super::RESTARTS_MIN, super::super::restarts_max());
    let train_pct = bench_usize("MOON_TUNER_BENCH_TRAIN_PCT", 90).clamp(1, 99);
    let train_n = super::super::train_split(&closes, train_pct as f64 / 100.0);
    assert!(
        train_n < total,
        "the real-snapshot diagnostic requires a non-empty holdout"
    );
    let min_n = (train_n / 10).max(1);
    let handle = SearchHandle::new();
    let full = Search::new(cols.clone(), &locked, slot_flags(), min_n, ne, train_n)
        .expect("the snapshot is larger than its min_n");

    let report = |what: &str, mask: &[bool]| {
        let out = full
            .run_masked(mask, restarts, 0x5EED, &handle)
            .expect("an uncancelled search answers");
        let applied = full.applied_ranges(&out.sel, true);
        let (tr, ho) = (
            full.tally(&applied, 0..train_n),
            full.tally(&applied, train_n..total),
        );
        let names: Vec<&str> = applied.iter().map(|(fi, _, _)| FIELDS[*fi].col).collect();
        println!(
            "[{what}] fields {} {:?}\n         in sample {:+.4} over {}\n         \
             OUT OF SAMPLE {:+.4} over {} (pf {:.2}, dd {:.4})",
            names.len(),
            names,
            tr.profit,
            tr.n,
            ho.profit,
            ho.n,
            ho.profit_factor(),
            ho.max_dd
        );
        ho
    };

    println!(
        "\n[scope] {label} - train {train_n}, holdout {}",
        total - train_n
    );
    // The base rate: what the period pays with no filter at all. Without it the two searches
    // cannot be read — "out of sample +33" means one thing against a baseline of -200 and the
    // opposite against a baseline of +400.
    let base = report("no filter", &vec![false; FIELDS.len()]);
    let all_fields = report("all fields", full.free_mask());

    let budget = budget_for(super::super::search::logical_cores()).expect(
        "the composition diagnostic needs a machine the feature actually runs on - see \
         HEAVY_SEARCH_MIN_CORES",
    );
    let beam_width_min =
        bench_usize("MOON_TUNER_BENCH_BEAM_MIN", budget.beam_width_min).clamp(1, FIELDS.len());
    let beam_width_max = bench_usize("MOON_TUNER_BENCH_BEAM_MAX", budget.beam_width_max)
        .clamp(beam_width_min, FIELDS.len());
    let seed_groups =
        bench_usize("MOON_TUNER_BENCH_SEEDS", budget.seed_groups).min(restarts.max(1));
    println!(
        "[budget] cores {} -> ranking restarts {}, folds {}, max fields {}, beam {}-{}, seeds {}",
        budget.cores,
        budget.ranking_restarts(restarts),
        budget.folds,
        budget.max_fields,
        beam_width_min,
        beam_width_max,
        seed_groups
    );
    // Through the production path, not a local rebuild of it: a diagnostic that cuts its own
    // folds can report on a geometry the product no longer builds.
    let folds = super::super::build_folds(
        &cols,
        &locked,
        &slot_flags(),
        &closes,
        min_n,
        ne,
        train_n,
        budget.folds,
    );
    println!(
        "[folds] {:?}",
        folds
            .iter()
            .map(|f| (f.search.train_n(), f.validate.end))
            .collect::<Vec<_>>()
    );
    // What each control RETAINS on every fold's validation stretch, which is the quantity the
    // retention floor is stated against. Printed because a floor that silently becomes the
    // binding selectivity bar looks exactly like a selector that found nothing.
    for (what, mask) in [
        ("no filter", vec![false; FIELDS.len()]),
        ("all fields", full.free_mask().to_vec()),
    ] {
        let retained: Vec<String> = folds
            .iter()
            .map(|f| {
                let out = f
                    .search
                    .run_masked(&mask, budget.ranking_restarts(restarts), 0x5EED, &handle)
                    .expect("an uncancelled search answers");
                let applied = f.search.applied_ranges(&out.sel, true);
                let kept = f.search.tally(&applied, f.validate.clone()).n;
                let base = f.search.tally(&[], f.validate.clone()).n;
                format!("{kept}/{base}")
            })
            .collect();
        println!("[retention {what}] {}", retained.join(" "));
    }
    let p = ComposeParams {
        ranking_restarts: budget.ranking_restarts(restarts),
        gate_restarts: restarts,
        seed: 0x5EED,
        round: true,
        max_fields: budget.max_fields,
        beam_width_min,
        beam_width_max,
        seed_groups,
    };
    // The vote, laid out. A composition that answers "no additional filters" is indistinguishable
    // from one that never had a measurable candidate, so the aggregates the decision is actually
    // taken on are printed rather than inferred.
    {
        let (inner, gate) = folds.split_at(folds.len() - 2);
        let no_filters = vec![false; FIELDS.len()];
        let all_fields = full.free_mask().to_vec();
        // An arbitrary field set named on the command line, so a set a previous run produced can
        // be re-scored under the CURRENT predicate. Without it, "the selector no longer picks
        // that set" cannot be told apart from "that set never had the evidence".
        let named: Vec<bool> = std::env::var("MOON_TUNER_BENCH_FIELDS")
            .ok()
            .map(|names| {
                let wanted: Vec<&str> = names.split(',').map(str::trim).collect();
                FIELDS
                    .iter()
                    .zip(full.free_mask())
                    .map(|(field, free)| *free && wanted.contains(&field.col))
                    .collect()
            })
            .unwrap_or_default();
        for (label, set, restarts_for) in [
            ("inner", inner, p.ranking_restarts),
            ("gate", gate, p.gate_restarts),
        ] {
            let mut masks = vec![("no filter", &no_filters), ("all fields", &all_fields)];
            if named.iter().any(|chosen| *chosen) {
                masks.push(("named set", &named));
            }
            for (what, mask) in masks {
                let Some(scores) = score_set(set, mask, &p, restarts_for, 1, &handle) else {
                    continue;
                };
                let q = summary(&scores);
                let per_fold: Vec<String> = scores
                    .iter()
                    .map(|f| {
                        let m = mean_quality(f.seeds.iter().copied());
                        format!("{:.0}tr/{:.0}%", m.trades, m.retention * 100.0)
                    })
                    .collect();
                println!(
                    "[vote {label} {what}] lift {:+.2}, profit {:+.2}, trades {:.1},                      retention {:.1}%, pf {:.2}, dd {:.2} | folds {}",
                    q.lift,
                    q.profit,
                    q.trades,
                    q.retention * 100.0,
                    q.profit_factor,
                    q.max_dd,
                    per_fold.join(" ")
                );
            }
        }
    }
    let composition_started = Instant::now();
    let out = compose(&folds, &p, &handle).expect("an uncancelled composition answers");
    let composition_seconds = composition_started.elapsed().as_secs_f64();
    let support: Vec<(&str, u8)> = out
        .chosen
        .iter()
        .enumerate()
        .filter(|(_, c)| **c)
        .map(|(fi, _)| (FIELDS[fi].col, out.support[fi]))
        .collect();
    println!(
        "[composition] decision {:?}; support out of {} folds: {support:?}",
        out.decision, out.folds
    );
    let composed = report("composed", &out.chosen);
    println!(
        "[verdict] out of sample vs the no-filter baseline {:+.4}: \
         all fields {:+.4}, composed {:+.4}; composition {:.2}s, elapsed {:.2?}",
        base.profit,
        all_fields.profit - base.profit,
        composed.profit - base.profit,
        composition_seconds,
        started.elapsed()
    );
    ScopeReport {
        strategy_id,
        core_uid,
        no_filters: base,
        all_fields,
        composed,
        composition_seconds,
    }
}

/// Print a composition comparison for one resolved snapshot scope.
pub fn report_pinned(scope: Scope) {
    report_one_scope(scope);
}

/// Print the dispersion of independent threshold runs on one snapshot scope.
pub fn report_spread(scope: Scope) {
    let total = scope.profits.len();
    let closes = scope.closes;
    let cols = Arc::new(Columns {
        profits: scope.profits,
        vals: scope.vals,
    });
    let locked: Vec<Option<(Option<f64>, Option<f64>)>> = FIELDS
        .iter()
        .map(|field| {
            if field.mapped() {
                None
            } else {
                Some((None, None))
            }
        })
        .collect();
    let ne = bench_usize("MOON_TUNER_BENCH_EDGES", 32)
        .clamp(super::super::EDGES_MIN, super::super::edges_max());
    let restarts = bench_usize("MOON_TUNER_BENCH_RESTARTS", 2_000)
        .clamp(super::super::RESTARTS_MIN, super::super::restarts_max());
    let train_pct = bench_usize("MOON_TUNER_BENCH_TRAIN_PCT", 90).clamp(1, 99);
    let train_n = super::super::train_split(&closes, train_pct as f64 / 100.0);
    let seeds = bench_usize("MOON_TUNER_BENCH_SPREAD_SEEDS", 8);
    let handle = SearchHandle::new();
    let full = Search::new(
        cols,
        &locked,
        slot_flags(),
        (train_n / 10).max(1),
        ne,
        train_n,
    )
    .expect("the snapshot is larger than its min_n");
    println!(
        "\n[spread] {} - train {train_n}, holdout {}, restarts {restarts}, edges {ne}",
        scope.label,
        total - train_n
    );
    let mut holdouts = Vec::with_capacity(seeds);
    for i in 0..seeds {
        // Seeds spelled out from the index rather than drawn: the whole point is a run another
        // machine can repeat and get the same spread.
        let seed = 0x5EED_u64.wrapping_add(i as u64 * 0x9E37_79B9_7F4A_7C15);
        let out = full
            .run_masked(full.free_mask(), restarts, seed, &handle)
            .expect("an uncancelled search answers");
        let applied = full.applied_ranges(&out.sel, true);
        let (tr, ho) = (
            full.tally(&applied, 0..train_n),
            full.tally(&applied, train_n..total),
        );
        println!(
            "[seed {i}] fields {} -> in sample {:+.4} over {}, OUT OF SAMPLE {:+.4} over {}",
            applied.len(),
            tr.profit,
            tr.n,
            ho.profit,
            ho.n
        );
        holdouts.push(ho.profit);
    }
    let mean = holdouts.iter().sum::<f64>() / holdouts.len().max(1) as f64;
    let lo = holdouts.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = holdouts.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let sd = (holdouts.iter().map(|v| (v - mean).powi(2)).sum::<f64>()
        / holdouts.len().max(1) as f64)
        .sqrt();
    println!(
        "[spread] out of sample over {} seeds: mean {mean:+.4}, sd {sd:.4}, min {lo:+.4}, max {hi:+.4}",
        holdouts.len()
    );
}
