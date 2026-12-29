//! Questions about other choices: removing trades, blacklisting coins, what an edit changed.
//!
//! Each answer that suggests a change checks itself on a later, held-out part of the window: on a
//! real replica only half the losing coin+strategy pairs of three weeks lost again afterwards, so a
//! figure fitted on the whole window alone would read as more certain than it is.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

use super::Scope;
use super::filter::{Reason, TradeFilter};
use super::run_sample::RunSample;
use super::stats::{self, Stats};
use super::trade::{self, Trade, Want};

/// Arguments of `reports_whatif`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WhatIfArgs {
    pub filter: TradeFilter,
    /// The trades to take away: the filter's own conditions, window and cores ignored.
    pub variant: TradeFilter,
    #[serde(default = "default_holdout")]
    pub holdout_pct: u32,
}

/// Thirty percent of the window held out unless asked otherwise.
pub(super) fn default_holdout() -> u32 {
    30
}

/// The metrics a comparison prints for each side.
const COMPARE: &[&str] = &[
    "trades",
    "winrate_pct",
    "profit_usdt_sum",
    "profit_factor",
    "max_drawdown_usdt",
    "unvalued",
];

/// A compact metrics object for a comparison.
fn brief(stats: &Stats) -> Value {
    let mut metrics = COMPARE
        .iter()
        .map(|m| (m.to_string(), stats::output(stats, m)))
        .collect::<serde_json::Map<_, _>>();
    metrics.insert(
        "profit_factor_state".into(),
        json!(stats.profit_factor_state()),
    );
    if let Some(counts) = stats::usdt_coverage(stats) {
        metrics.insert("usdt_coverage".into(), counts);
    }
    metrics.into()
}

/// Split trades in close order into the fitting part and the held-out later part.
fn split(trades: &[Trade], holdout_pct: u32) -> (&[Trade], &[Trade]) {
    let held = trades.len() * holdout_pct as usize / 100;
    trades.split_at(trades.len() - held)
}

/// Run `reports_whatif`.
///
/// Errors:
///     A bad argument, a read failure or a time-out.
pub fn whatif(scope: &Scope, args: WhatIfArgs) -> Result<Value> {
    ensure!(args.holdout_pct <= 90, "holdout_pct must be 0..90");
    let mut entry: Vec<&'static str> = Vec::new();
    for bound in &args.variant.entry {
        let field = trade::entry_field(&bound.field).ok_or_else(|| {
            anyhow::anyhow!("variant entry field {} is not a tuner field", bound.field)
        })?;
        if !entry.contains(&field) {
            entry.push(field);
        }
    }
    let ids = super::filter::strategy_ids(&args.variant)?;
    let want = Want {
        source: Vec::new(),
        text: false,
        entry: entry.clone(),
    };
    let (loaded, ()) = trade::load(scope, &args.filter, &want, |_, _| Ok(()))?;
    // The variant is matched on the same trades; its entry values sit at the front of each
    // trade's list, in the order requested above.
    let removed = super::filter::residual(&args.variant, &entry)?;
    let matches = |t: &Trade| {
        (ids.is_empty() || ids.contains(&(t.sid as i64)))
            && (args.variant.side.is_none()
                || args.variant.side
                    == Some(if t.short {
                        super::filter::Side::Short
                    } else {
                        super::filter::Side::Long
                    }))
            && removed.keeps(t)
    };
    Ok(removal_view(&loaded, args.holdout_pct, matches))
}

/// Project a removal-only comparison and expose the observed support on both sides.
fn removal_view(
    loaded: &trade::Loaded,
    holdout_pct: u32,
    matches: impl Fn(&Trade) -> bool,
) -> Value {
    let side = |part: &[Trade]| {
        let (gone, kept): (Vec<&Trade>, Vec<&Trade>) =
            part.iter().partition(|trade| matches(trade));
        let fact = stats::of(part.iter());
        let variant = stats::of(kept.iter().copied());
        let removed = stats::of(gone.iter().copied());
        let trade_support = match (fact.trades, variant.trades) {
            (0, _) => "no_factual_trades",
            (_, 0) => "all_trades_removed",
            (_, 1) => "one_trade_retained",
            _ => "multiple_trades_retained",
        };
        json!({"fact":brief(&fact),"variant":brief(&variant),"removed":brief(&removed),
            "support":{"fact_rows":part.len(),"removed_rows":gone.len(),
                "retained_rows":kept.len(),"trade_support":trade_support}})
    };
    let (train, holdout) = split(&loaded.trades, holdout_pct);
    let holdout_status = match (holdout_pct, holdout.is_empty()) {
        (0, _) => "not_requested",
        (_, true) => "empty",
        _ => "observed",
    };
    let totals = stats::of(&loaded.trades);
    json!({
        "train": side(train),
        "holdout": side(holdout),
        "holdout_pct": holdout_pct,
        "holdout_status": holdout_status,
        "split": {
            "rule":"All filtered replica rows ordered by close_utc_ms, core, new_rec_id; holdout has floor(rows * pct / 100) rows before variant removal. Equal close times may straddle the cut; legacy rows can tie on all keys.",
            "train_rows":train.len(), "holdout_rows":holdout.len(),
            "last_train_close_ms":train.last().map(|t| t.close_ms),
            "first_holdout_close_ms":holdout.first().map(|t| t.close_ms)
        },
        "coverage": super::aggregate::coverage(loaded, &totals),
        "model": "Historical removal-only comparison over available rows. Zero retained rows means the calculation removed every row in that partition. Replacement entries and future applicability are unknown.",
    })
}

/// Arguments of `blacklist_candidates`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlacklistArgs {
    /// The trades to search in; absent when a backtest is the sample.
    pub filter: Option<TradeFilter>,
    #[serde(default = "default_min_trades")]
    pub min_trades: u32,
    #[serde(default = "default_holdout")]
    pub holdout_pct: u32,
    #[serde(default)]
    pub list: CoinList,
}

/// The strategy's list the candidates are for, searched one at a time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoinList {
    #[default]
    Black,
    White,
}

/// Five trades of a coin before it is a candidate, as in the tuner.
fn default_min_trades() -> u32 {
    5
}

/// Run `blacklist_candidates`: the tuner's own coin pick, per strategy, with its holdout check.
///
/// Errors:
///     A bad argument, a read failure or a time-out.
pub fn coins(scope: &Scope, run: Option<&RunSample>, args: BlacklistArgs) -> Result<Value> {
    ensure!(args.holdout_pct <= 90, "holdout_pct must be 0..90");
    ensure!(args.min_trades >= 1, "min_trades must be at least 1");
    let (loaded, lists) = match (&args.filter, run) {
        (Some(filter), None) => trade::load(scope, filter, &Want::default(), conn_lists)?,
        (None, Some(run)) => {
            let loaded = run.loaded(&[]);
            let conn = crate::db::open_reader().map_err(super::read_error)?;
            let lists = conn_lists(&conn, &loaded.trades)?;
            (loaded, lists)
        }
        (None, None) => bail!("supply filter, or backtest to search in a finished run"),
        (Some(_), Some(_)) => bail!("supply either filter or backtest"),
    };
    let mut keyed = Vec::new();
    let mut unvalued = 0;
    let mut funding = 0;
    // The loaded rows are already ordered by close across all cores. Equal-time tie order
    // inside the tuner cannot affect the reported boundary time.
    let mut groups = HashMap::new();
    for t in &loaded.trades {
        if t.reason == super::filter::Reason::Funding {
            funding += 1;
            continue;
        }
        let Some(profit) = t.profit_usdt else {
            unvalued += 1;
            continue;
        };
        let key = key(t.core, t.sid);
        let (latest, times) = groups.entry(key.clone()).or_insert((t, Vec::new()));
        *latest = t;
        times.push(t.close_ms);
        keyed.push(crate::db::tuner::coin_pick::KeyedTrade {
            key,
            trade: crate::db::tuner::coin_pick::CoinTrade {
                token: t.coin.to_string(),
                close: t.close_ms,
                profit,
            },
        });
    }
    let settings = crate::db::tuner::coin_pick::PickSettings {
        min_trades: args.min_trades,
        holdout_pct: args.holdout_pct,
        black: args.list == CoinList::Black,
        white: args.list == CoinList::White,
    };
    let progress = crate::db::tuner::coin_pick::BatchProgress::default();
    let picks =
        crate::db::tuner::coin_pick::coin_picks_from_rows(keyed, &lists, settings, &progress)
            .unwrap_or_default();
    let mut out: Vec<(bool, Value)> = picks
        .into_iter()
        .map(|(k, pick)| {
            let (strategy, times) = &groups[&k];
            let candidates = match args.list {
                CoinList::Black => &pick.black,
                CoinList::White => &pick.white,
            };
            let useful = matches!(pick.verdict, crate::db::tuner::coin_pick::PickVerdict::Useful);
            let tally = |t: &crate::db::metrics::Tally| json!({"trades":t.n,"profit_usdt":stats::round(t.profit,2),"winrate_pct":stats::round(t.winrate(),2)});
            (useful, json!({
                "core": strategy.core.to_string(), "strategy_id": strategy.sid.to_string(), "strategy_name": strategy.name.as_ref(),
                "verdict": format!("{:?}", pick.verdict),
                "candidates": candidates.iter().map(|c| json!({"coin":c.token,"trades":c.n,"profit_usdt":stats::round(c.profit,2)})).collect::<Vec<_>>(),
                "last_train_close_ms": pick.train_n.checked_sub(1).and_then(|i| times.get(i)),
                "first_holdout_close_ms": times.get(pick.train_n),
                "train_trades": pick.train_n, "holdout_trades": pick.holdout_n,
                "holdout": {"fact": tally(&pick.fact_holdout), "with_saved_list": tally(&pick.manual_holdout), "with_candidates": tally(&pick.pick_holdout)},
            }))
        })
        .collect();
    // Strategies whose candidates held up on the later part come first.
    out.sort_by_key(|(useful, _)| std::cmp::Reverse(*useful));
    let total = out.len();
    let strategies: Vec<Value> = out.into_iter().take(100).map(|(_, v)| v).collect();
    let (list, lists) = match args.list {
        CoinList::Black => (
            "black",
            "coins already in the strategy's saved blacklist are not proposed again; lists come from the strategy archive the Station keeps in step with the core",
        ),
        // The fit sees only the trades the saved lists admit.
        CoinList::White => (
            "white",
            "candidates are a whole CoinsWhiteList to trade alone, not coins to add: a strategy with a saved whitelist gets the part of it to keep, and coins of its saved blacklist are left out; lists come from the strategy archive the Station keeps in step with the core",
        ),
    };
    Ok(json!({
        "list": list,
        "sample": run.map(RunSample::told),
        "strategies": strategies,
        "total_strategies": total,
        "unvalued_trades_left_out": unvalued, "funding_rows_left_out":funding,
        "cores_on_own_clock":loaded.cores_without_clock_offset.iter().map(u64::to_string).collect::<Vec<_>>(),
        "split":{"requested_holdout_pct":args.holdout_pct,"effective_holdout_pct":args.holdout_pct.clamp(*crate::db::tuner::coin_pick::HOLDOUT_PCT_RANGE.start(), *crate::db::tuner::coin_pick::HOLDOUT_PCT_RANGE.end()),
            "boundary_clock":"Report close times use the available millisecond column, falling back to whole seconds. The report axis applies the measured core offset when available; cores_on_own_clock retain their producer-local clock.",
            "rule":"Per core/strategy, valued non-funding trades ordered by close, then profit and normalized coin. Round the target training count; advance to a change in close time if possible, otherwise back up. All-equal timestamps stay in training."},
        "lists": lists,
    }))
}

/// The strategy-list key the coin pick groups by.
fn key(core: u64, sid: u64) -> String {
    format!("{sid}@{core}")
}

/// Read just the strategies in this report, within its original snapshot.
fn conn_lists(
    conn: &rusqlite::Connection,
    trades: &[Trade],
) -> Result<HashMap<String, crate::db::tuner::coin_pick::ManualLists>> {
    let pairs = trades
        .iter()
        .map(|t| (t.sid, t.core))
        .collect::<HashSet<_>>()
        .into_iter()
        .map(|(sid, core)| (key(core, sid), (sid as i64, core as i64)))
        .collect();
    crate::db::tuner::coin_pick::saved_lists_for(conn, &pairs).map_err(super::read_error)
}

/// Arguments of `strategy_effect`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectArgs {
    pub core: String,
    pub strategy_id: String,
    /// The edit: a version's `valid_from` from `strategy_versions`.
    pub valid_from_ms: i64,
    #[serde(default = "default_window_days")]
    pub window_days: u32,
    #[serde(default)]
    pub include_emulator: bool,
    #[serde(default = "default_include_funding")]
    pub include_funding: bool,
}

/// Two weeks on each side unless asked otherwise.
fn default_window_days() -> u32 {
    14
}

/// `strategy_effect` counts funding rows unless the caller says otherwise.
fn default_include_funding() -> bool {
    true
}

/// Run `strategy_effect`: the strategy's trades before and after one edit, in one pass.
///
/// Errors:
///     A bad argument, a read failure or a time-out.
pub fn effect(scope: &Scope, args: EffectArgs) -> Result<Value> {
    ensure!(
        (1..=90).contains(&args.window_days),
        "window_days must be 1..90"
    );
    let window = i64::from(args.window_days) * 86_400_000;
    let now = crate::util::now_unix_ms_i64();
    let from = args.valid_from_ms.saturating_sub(window);
    let to = args.valid_from_ms.saturating_add(window).min(now);
    ensure!(to > args.valid_from_ms, "the edit is in the future");
    let filter = TradeFilter {
        from_ms: Some(from),
        to_ms: Some(to),
        strategy_ids: vec![args.strategy_id.clone()],
        include_emulator: args.include_emulator,
        exclude_reason: if args.include_funding {
            vec![]
        } else {
            vec![Reason::Funding]
        },
        ..Default::default()
    };
    let want = Want {
        source: vec!["emulator"],
        ..Want::default()
    };
    let (loaded, ()) = trade::load(scope, &filter, &want, |_, _| Ok(()))?;
    Ok(effect_windows(&loaded, args))
}

/// The strategy's trades split at the edit into before and after windows, each with its stats.
fn effect_windows(loaded: &trade::Loaded, args: EffectArgs) -> Value {
    let (before, after): (Vec<&Trade>, Vec<&Trade>) = loaded
        .trades
        .iter()
        .partition(|t| t.close_ms < args.valid_from_ms);
    let describe = |rows: &[&Trade], from, to| {
        let stats = stats::of(rows.iter().copied());
        let mut flags = [0; 3];
        for row in rows {
            let flag = match row.source.first() {
                Some(rusqlite::types::Value::Integer(0)) => 0,
                Some(rusqlite::types::Value::Integer(1)) => 1,
                _ => 2,
            };
            flags[flag] += 1;
        }
        let state = if rows.is_empty() {
            "no_matching_rows"
        } else if stats.trades == 0 {
            "funding_only"
        } else {
            "trades"
        };
        let mut coverage = super::aggregate::window_coverage(loaded, &stats, from, to);
        coverage["matching_rows"] = json!(rows.len());
        coverage["emulator_flags"] = json!({"false":flags[0],"true":flags[1],"unknown":flags[2]});
        coverage["history_complete"] = Value::Null;
        let window = json!({"from_ms":from,"to_ms":to,"metrics":brief(&stats),"coverage":coverage,"selection_state":state});
        (stats, window)
    };
    let (before, before_window) = describe(&before, loaded.from_ms, args.valid_from_ms);
    let (after, after_window) = describe(&after, args.valid_from_ms, loaded.to_ms);
    let small = before.trades < 20 || after.trades < 20;
    json!({
        "core": args.core, "strategy_id": args.strategy_id, "valid_from_ms": args.valid_from_ms,
        "before": before_window, "after": after_window,
        "selection":{"date_field":"close","window_days":args.window_days,
            "include_emulator":args.include_emulator,"include_funding":args.include_funding,
            "emulator_policy":if args.include_emulator {"all stored flag values included"} else {"standard report exclusion: a missing/NULL flag can pass; stored nonzero flags are filtered when the replica has the column"},
            "funding_policy":if args.include_funding {"funding contributes to money metrics and is counted separately from trades"} else {"funding rows excluded"}},
        "small_sample": small,
        "caveat": "The windows contain only rows available in the replica. Zero matching rows gives no evidence about unreplicated history. Market conditions can differ between windows; results cannot establish an effect of the edit.",
    })
}

#[cfg(test)]
mod tests;
