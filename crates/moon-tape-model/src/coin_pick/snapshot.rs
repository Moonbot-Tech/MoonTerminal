//! In-memory diagnostics for a coin pick already read by the application.

use super::*;

/// Print fresh-deal profit and drawdown without publishing any strategy or coin identities.
fn print_tally(label: &str, value: &Tally) {
    println!(
        "{label}: n={} profit={:.6} pf={:.6} dd={:.6}",
        value.n,
        value.profit,
        value.profit_factor(),
        value.max_dd
    );
}

/// Explain whether the legacy fit or its fixed train-only fallback supplied the whitelist.
pub fn trace(rows: &[CoinTrade], p: &CoinPickParams, pick: &CoinPick) {
    let mut rows = rows.to_vec();
    for row in &mut rows {
        row.token = coin_match_key(&row.token);
    }
    rows.sort_by(|a, b| {
        a.close
            .cmp(&b.close)
            .then_with(|| a.profit.total_cmp(&b.profit))
            .then_with(|| a.token.cmp(&b.token))
    });
    let (train, holdout) = rows.split_at(pick.train_n);
    let mb = CoinMask::new(&p.manual_black);
    let mw = CoinMask::new(&p.manual_white);
    let manual = |r: &CoinTrade| allowed(&r.token, &mb, &mw);
    let scores = score_rows(train, manual);
    let fitted_black = if p.black {
        gated_candidates(&scores, p, true, MAX_PICK)
    } else {
        HashSet::new()
    };
    let legacy = super::whitelist::legacy(train, &scores, p, &fitted_black, MAX_PICK);
    let fallback = if p.white && legacy.is_empty() && fitted_black.is_empty() {
        super::whitelist::fallback(&scores, p.min_trades, MAX_PICK)
    } else {
        HashSet::new()
    };
    let source = if !p.white {
        "disabled"
    } else if !legacy.is_empty() {
        "legacy"
    } else if !fitted_black.is_empty() {
        "legacy-blacklist"
    } else if !pick.white.is_empty() {
        "top20"
    } else {
        "none"
    };
    println!(
        "WHITELIST source={source} fixed_n={} legacy_coins={} fallback_coins={}",
        super::whitelist::TOP_N,
        legacy.len(),
        fallback.len()
    );
    println!(
        "A train_n={} holdout_n={} verdict={:?} black={} white={}",
        pick.train_n,
        pick.holdout_n,
        pick.verdict,
        pick.black.len(),
        pick.white.len()
    );
    print_tally("FACT", &pick.fact_holdout);
    print_tally("MANUAL", &pick.manual_holdout);
    print_tally("PICK", &pick.pick_holdout);
    let black: HashSet<_> = pick.black.iter().map(|c| &c.token).collect();
    let white: HashSet<_> = pick.white.iter().map(|c| &c.token).collect();
    let keep = |r: &CoinTrade| {
        manual(r) && !black.contains(&r.token) && (white.is_empty() || white.contains(&r.token))
    };
    let touched = holdout.iter().filter(|r| manual(r) && !keep(r)).count();
    let mut moments = Moments::default();
    for row in holdout.iter().filter(|r| manual(r)) {
        moments.push(row.profit);
    }
    let floor = (NOISE_ABS_SHARE * pick.fact_holdout.profit.abs())
        .max(moments.sd() * (touched as f64).sqrt());
    println!(
        "FLOOR touched={touched} floor={floor:.6} gain={:.6}",
        pick.pick_holdout.profit - pick.manual_holdout.profit
    );
}
