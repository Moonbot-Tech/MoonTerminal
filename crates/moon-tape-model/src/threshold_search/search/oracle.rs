//! Sequential exhaustive reference used by both synthetic and snapshot regressions.

use super::*;
use crate::fields::{FIELDS, FieldClass};

/// Deterministic value generator, so a fixture is reproducible and comparable across runs.
///
/// Deliberately NOT the search's own PRNG: fixtures must not shift when that stream changes.
pub(super) struct Lcg(pub(super) u64);

impl Lcg {
    /// Advance and return the next 64-bit state.
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    /// Uniform value in `[0, 1)`.
    pub(super) fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform integer in `0..n`.
    #[cfg(test)]
    pub(super) fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// A handle no test cancels, for the searches that are meant to run to completion.
pub(super) fn uncancelled() -> SearchHandle {
    SearchHandle::new()
}

/// Exhaustive pair scan: the search's original candidate loop, kept as the oracle for
/// [`best_pair`].
///
/// Enumerates `i` then `j` ascending and keeps the first strict maximum, which is exactly the
/// tie-breaking rule the fast path has to reproduce.
/// Eligibility restricts both implementations to the same representable saved bounds.
fn best_pair_reference(
    pre_profit: &[f64],
    pre_count: &[usize],
    min_n: usize,
    tot_c: usize,
    floor: f64,
    open_top: bool,
    eligible: Option<(&[bool], &[bool])>,
) -> Option<(usize, usize)> {
    let ne = pre_profit.len() - 1;
    let mut best: Option<(usize, usize)> = None;
    let mut best_p = floor;
    for i in 0..ne {
        for j in (i + 1)..=ne {
            if eligible.is_some_and(|(lower, upper)| !lower[i] || !upper[j]) {
                continue;
            }
            // A Min-only field's slice always runs to the top edge.
            if open_top && j != ne {
                continue;
            }
            let c = pre_count[j] - pre_count[i];
            if c < min_n {
                continue;
            }
            if c == tot_c {
                continue;
            }
            let p = pre_profit[j] - pre_profit[i];
            if p > best_p {
                best_p = p;
                best = Some((i, j));
            }
        }
    }
    best
}

/// The whole original restart loop: full-trade scans and the exhaustive pair search, one restart
/// after another on this thread.
///
/// Mirrors the fast path's use of the PRNG exactly — the same draws in the same order within a
/// restart, from the same per-restart seed — so a difference in the result is a difference in the
/// ALGORITHM or in the merge, not in the random stream. Keeping the best only on a STRICT
/// improvement is the sequential tie-break the parallel merge has to reproduce.
pub(super) fn run_reference(
    s: &Search,
    allow: &[bool],
    restarts: usize,
    seed: u64,
) -> Option<Outcome> {
    let mut best_global: Option<Outcome> = None;
    for restart in 0..restarts {
        let mut rng = Rng(restart_seed(seed, restart));
        let outcome = one_restart_reference(s, allow, restart, &mut rng);
        if best_global
            .as_ref()
            .is_none_or(|best| outcome.profit > best.profit)
        {
            best_global = Some(outcome);
        }
    }
    best_global
}

/// One restart, computed the original way, over the fields `allow` admits.
///
/// The draws are taken for every SEARCHABLE field — both at initialization and in the per-pass
/// shuffle — and only the assignment and the visit are withheld, mirroring the production rule
/// that keeps the random stream a property of the search rather than of the mask.
/// Unrepresentable random starts are discarded after consuming their usual draws.
fn one_restart_reference(s: &Search, allow: &[bool], restart: usize, rng: &mut Rng) -> Outcome {
    let nf = s.field_count();
    let (n, ne) = (s.n, s.ne);
    let mut sel: Vec<Option<(usize, usize)>> = vec![None; nf];
    if restart > 0 {
        let mut slots_used = 0usize;
        for (fi, sl) in sel.iter_mut().enumerate() {
            if !s.free[fi] {
                continue;
            }
            if rng.below(100) < 30 {
                if s.is_slot[fi] {
                    if slots_used >= 2 {
                        continue;
                    }
                    slots_used += 1;
                }
                let i = rng.below(ne);
                let j = i + 1 + rng.below(ne - i);
                if allow[fi] {
                    *sl = s.eligible[fi]
                        .as_ref()
                        .is_none_or(|(lower, upper)| lower[i] && upper[j])
                        .then_some((i, j));
                }
            }
        }
    }
    let mut pass: Vec<Vec<bool>> = vec![vec![true; n]; nf];
    // `base_fail` spans the whole sample; a restart only ever addresses the train window.
    let mut fail: Vec<u16> = s.base_fail[..n].to_vec();
    for fi in 0..nf {
        if let Some((i, j)) = sel[fi] {
            for t in 0..n {
                let b = s.bins_of(fi)[t];
                let ok = b != BELOW && (i..j).contains(&(b as usize));
                if !ok {
                    fail[t] += 1;
                }
                pass[fi][t] = ok;
            }
        }
    }
    // Over every SEARCHABLE field, like the initialization above and for the same reason: the
    // shuffle spends one draw per element, so ordering only the allowed ones would make the
    // random stream a property of the mask.
    let mut order: Vec<usize> = (0..nf).filter(|fi| s.free[*fi]).collect();
    for _pass_no in 0..MAX_PASSES {
        if restart > 0 {
            for k in (1..order.len()).rev() {
                order.swap(k, rng.below(k + 1));
            }
        }
        let mut changed = false;
        for &fi in &order {
            if !allow[fi] {
                continue;
            }
            let best = best_for_field_reference(s, fi, &sel, &pass[fi], &fail);
            if best != sel[fi] {
                sel[fi] = best;
                changed = true;
                for t in 0..n {
                    let ok = match best {
                        None => true,
                        Some((i, j)) => {
                            let b = s.bins_of(fi)[t];
                            b != BELOW && (i..j).contains(&(b as usize))
                        }
                    };
                    if ok != pass[fi][t] {
                        if ok {
                            fail[t] -= 1;
                        } else {
                            fail[t] += 1;
                        }
                        pass[fi][t] = ok;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    loop {
        let mut removed = false;
        for fi in 0..nf {
            if !allow[fi] || sel[fi].is_none() {
                continue;
            }
            let redundant = (0..n).all(|t| pass[fi][t] || fail[t] > 1);
            if redundant {
                sel[fi] = None;
                for t in 0..n {
                    if !pass[fi][t] {
                        fail[t] -= 1;
                        pass[fi][t] = true;
                    }
                }
                removed = true;
            }
        }
        if !removed {
            break;
        }
    }
    let mut profit = 0.0f64;
    // `t` indexes the failure flag and the profit column together. A one-slice iterator drops one.
    #[allow(clippy::needless_range_loop)]
    for t in 0..n {
        if fail[t] == 0 {
            profit += s.cols.profits[t];
        }
    }
    Outcome { sel, profit }
}

/// One field's best representable range, computed by scanning every trade and every pair.
fn best_for_field_reference(
    s: &Search,
    fi: usize,
    sel: &[Option<(usize, usize)>],
    selfpass: &[bool],
    fail: &[u16],
) -> Option<(usize, usize)> {
    let (n, ne) = (s.n, s.ne);
    let mut bp = vec![0.0f64; ne + 1];
    let mut bc = vec![0usize; ne + 1];
    let (mut tot_p, mut tot_c) = (0.0f64, 0usize);
    for t in 0..n {
        let others_ok = fail[t] == u16::from(!selfpass[t]);
        if !others_ok {
            continue;
        }
        tot_p += s.cols.profits[t];
        tot_c += 1;
        let b = s.bins_of(fi)[t];
        let idx = if b == BELOW { ne } else { b as usize };
        bp[idx] += s.cols.profits[t];
        bc[idx] += 1;
    }
    let mut pre_p = vec![0.0f64; ne + 1];
    let mut pre_c = vec![0usize; ne + 1];
    for k in 0..ne {
        pre_p[k + 1] = pre_p[k] + bp[k];
        pre_c[k + 1] = pre_c[k] + bc[k];
    }
    let slot_full = s.is_slot[fi]
        && s.locked_slots
            + sel
                .iter()
                .enumerate()
                .filter(|(o, x)| *o != fi && s.is_slot[*o] && x.is_some())
                .count()
            >= 2;
    if slot_full {
        return None;
    }
    best_pair_reference(
        &pre_p,
        &pre_c,
        s.min_n,
        tot_c,
        tot_p + improvement_margin(tot_p),
        FIELDS[fi].min_only(),
        s.eligible[fi]
            .as_ref()
            .map(|(lower, upper)| (lower.as_slice(), upper.as_slice())),
    )
}

/// Which strategy slot class each `FIELDS` entry belongs to, as the search expects it.
fn slot_flags() -> Vec<bool> {
    FIELDS
        .iter()
        .map(|s| s.class == FieldClass::DeltaSlot)
        .collect()
}

/// Nothing fixed: every field is searched.
pub(super) fn all_free() -> Vec<Option<(Option<f64>, Option<f64>)>> {
    vec![None; FIELDS.len()]
}

/// Build a synthetic sample of `n` trades shaped like real report data.
///
/// Two properties matter and are reproduced deliberately: several columns are mostly ONE repeated
/// value, which collapses quantile edges into duplicates and is what makes the full-coverage
/// rejection fire on ranges other than the full span; and profit is heavy-tailed around zero.
pub(super) fn synthetic(n: usize, seed: u64) -> (Vec<f64>, Vec<Vec<f64>>) {
    let mut rng = Lcg(seed | 1);
    let nf = FIELDS.len();
    let mut profits = Vec::with_capacity(n);
    let mut vals = vec![Vec::with_capacity(n); nf];
    for _ in 0..n {
        let u = rng.unit();
        profits.push((u - 0.52) * 40.0 / (0.05 + rng.unit()));
        for (fi, col) in vals.iter_mut().enumerate() {
            let v = if fi % 3 == 0 && rng.unit() < 0.8 {
                0.0
            } else {
                (rng.unit() - 0.5) * 100.0
            };
            col.push(v);
        }
    }
    (profits, vals)
}

/// Build a search over the WHOLE fixture, or panic with a message naming the fixture.
pub(super) fn build(
    profits: Vec<f64>,
    vals: &[Vec<f64>],
    locked: &[Option<(Option<f64>, Option<f64>)>],
    min_n: usize,
    ne: usize,
) -> Search {
    let train_n = profits.len();
    build_split(profits, vals, locked, min_n, ne, train_n)
}

/// Build a search that may fit on only the first `train_n` trades of the fixture.
pub(super) fn build_split(
    profits: Vec<f64>,
    vals: &[Vec<f64>],
    locked: &[Option<(Option<f64>, Option<f64>)>],
    min_n: usize,
    ne: usize,
    train_n: usize,
) -> Search {
    try_build(profits, vals, locked, min_n, ne, train_n).expect("fixture is larger than its min_n")
}

/// Build a search that may legitimately be REFUSED, for the cases where refusal is the assertion.
pub(super) fn try_build(
    profits: Vec<f64>,
    vals: &[Vec<f64>],
    locked: &[Option<(Option<f64>, Option<f64>)>],
    min_n: usize,
    ne: usize,
    train_n: usize,
) -> Option<Search> {
    Search::new(
        Arc::new(Columns {
            profits,
            vals: vals.to_vec(),
        }),
        locked,
        slot_flags(),
        min_n,
        ne,
        train_n,
    )
}

/// The bounds a result finally applies, through the production rule itself.
pub(super) fn applied_bounds(s: &Search, out: &Outcome, _ne: usize) -> Vec<AppliedRange> {
    s.applied_ranges(&out.sel, false)
}

/// Assert two outcomes are the same selection and the same profit, bit for bit.
///
/// The trade count is not compared because it is not independent: given the sample, `sel` alone
/// determines it, so a mismatch could only show up as a `sel` mismatch first.
pub(super) fn assert_outcomes_match(fast: Option<Outcome>, slow: Option<Outcome>, what: &str) {
    match (fast, slow) {
        (None, None) => {}
        (Some(f), Some(s)) => {
            assert_eq!(f.sel, s.sel, "{what}: selected ranges differ");
            assert_eq!(
                f.profit.to_bits(),
                s.profit.to_bits(),
                "{what}: profit differs ({} vs {})",
                f.profit,
                s.profit
            );
        }
        (f, s) => panic!(
            "{what}: one side found a result and the other did not ({} vs {})",
            f.is_some(),
            s.is_some()
        ),
    }
}

#[cfg(feature = "test-support")]
mod snapshot {
    use super::*;

    /// How many times each configuration is timed. The reported figure is the MINIMUM: this machine
    /// runs the terminal and other work alongside the benchmark, so a single sample is dominated by
    /// scheduling noise, and the minimum is the least contaminated estimate of the real cost.
    const BENCH_REPEATS: usize = 3;

    /// Time the fast path against the reference implementation on one configuration.
    ///
    /// Both run in the SAME process, back to back, under the same load — comparing against numbers
    /// remembered from an earlier process is how noise gets mistaken for a speedup. The ratio is the
    /// whole distance travelled: the reference is the ORIGINAL algorithm run sequentially, so it
    /// folds the linear pair search and the restart fan-out together rather than isolating either.
    fn compare(label: &str, profits: &[f64], vals: &[Vec<f64>], ne: usize, restarts: usize) {
        let min_n = (profits.len() / 5).max(1);
        let search = build(profits.to_vec(), vals, &all_free(), min_n, ne);
        let seed = 0x9E37_79B9_7F4A_7C15;
        let mut fast_best = f64::INFINITY;
        let mut slow_best = f64::INFINITY;
        let mut outcome = None;
        for _ in 0..BENCH_REPEATS {
            let started = std::time::Instant::now();
            let got = search.run(restarts, seed, &uncancelled());
            fast_best = fast_best.min(started.elapsed().as_secs_f64() * 1000.0);
            outcome = got;

            let started = std::time::Instant::now();
            let reference = run_reference(&search, search.free_mask(), restarts, seed);
            slow_best = slow_best.min(started.elapsed().as_secs_f64() * 1000.0);
            // The benchmark doubles as an equivalence check: a "speedup" that changed the answer is
            // not a speedup.
            assert_eq!(
                outcome.as_ref().map(|o| &o.sel),
                reference.as_ref().map(|o| &o.sel),
                "{label}: fast and reference disagree at ne={ne}"
            );
        }
        let profit = outcome.as_ref().map(|o| o.profit).unwrap_or(0.0);
        let ranges = outcome
            .as_ref()
            .map(|o| o.sel.iter().filter(|s| s.is_some()).count())
            .unwrap_or(0);
        println!(
            "[bench] {label:<22} n={:<6} ne={ne:<4} r={restarts:<4} \
         old {slow_best:>8.1} ms -> new {fast_best:>8.1} ms  = {:>5.2}x   \
         profit={profit:+.2} ranges={ranges}",
            profits.len(),
            slow_best / fast_best,
        );
    }

    /// Check the real snapshot against the independent sequential oracle.
    pub fn check_snapshot(profits: Vec<f64>, vals: Vec<Vec<f64>>) {
        let n = profits.len();
        let search = build(profits, &vals, &all_free(), n / 5, 64);
        let fast = search.run(3, 0x5EED, &uncancelled());
        let slow = run_reference(&search, search.free_mask(), 3, 0x5EED);
        assert_outcomes_match(fast, slow, "real snapshot");
    }

    /// Report the train and holdout tallies of an ordered snapshot.
    pub fn report_snapshot_holdout(profits: Vec<f64>, vals: Vec<Vec<f64>>) {
        let (n, ne, restarts) = (profits.len(), 64usize, 100usize);
        println!("[holdout] trades={n} ne={ne} restarts={restarts}");
        for pct in [100usize, 80, 70, 50] {
            let train_n = n * pct / 100;
            let search = build_split(profits.clone(), &vals, &all_free(), n / 5, ne, train_n);
            let out = search
                .run(restarts, 0x5EED, &uncancelled())
                .expect("the real snapshot is far larger than its min_n");
            let applied = applied_bounds(&search, &out, ne);
            let train = search.tally(&applied, 0..train_n);
            let hold = search.tally(&applied, train_n..n);
            assert!(train.n > 0, "train share {pct}% left nothing to fit on");
            // A held-back RANGE exists exactly when a split was asked for. How many trades in it
            // still pass the ranges is the very thing being reported, so it is printed, not asserted.
            assert_eq!(train_n < n, pct < 100, "train share {pct}%");
            println!(
                "[holdout] train {pct:>3}% | ranges {:<2} | in  {:>+10.2} over {:<6} WR {:>4.1}% \
             PF {:>5.2} DD {:>9.2} | out {:>+10.2} over {:<6} WR {:>4.1}% PF {:>5.2} DD {:>9.2}",
                applied.len(),
                train.profit,
                train.n,
                train.winrate(),
                train.profit_factor(),
                train.max_dd,
                hold.profit,
                hold.n,
                hold.winrate(),
                hold.profit_factor(),
                hold.max_dd,
            );
        }
    }

    /// Benchmark synthetic fixtures and an optional report supplied by the caller.
    pub fn bench_snapshot(from_snapshot: impl FnOnce() -> Option<(Vec<f64>, Vec<Vec<f64>>)>) {
        println!(
            "[bench] fields={} repeats={BENCH_REPEATS} (reporting the minimum)",
            FIELDS.len()
        );
        for &n in &[500usize, 5_000] {
            let (profits, vals) = synthetic(n, 12345);
            for &ne in &[16usize, 64, 128] {
                compare("synthetic", &profits, &vals, ne, 20);
            }
        }
        let (profits, vals) = synthetic(26_000, 12345);
        for &ne in &[64usize, 128] {
            compare("synthetic", &profits, &vals, ne, 20);
        }

        match from_snapshot() {
            Some((profits, vals)) => {
                // 512 is the ceiling, and the deepest slicing is where a bin index could collide with
                // the BELOW sentinel — `compare` asserts the fast path against the reference on every
                // repeat, so this row doubles as the equivalence check at that depth.
                for &ne in &[16usize, 64, 128, 256, 512] {
                    compare("real snapshot", &profits, &vals, ne, 20);
                }
                compare("real snapshot", &profits, &vals, 64, 100);
            }
            None => println!("[bench] MOON_TUNER_BENCH_DB unset - real-data rows skipped"),
        }
    }
}

#[cfg(feature = "test-support")]
pub use snapshot::{bench_snapshot, check_snapshot, report_snapshot_holdout};
