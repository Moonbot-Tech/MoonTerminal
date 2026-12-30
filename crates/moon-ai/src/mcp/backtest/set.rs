//! A saved set of the Backtest page as the tapes of a run.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use moon_backtest::tuner::history::lacking_candles;
use moon_core::automation::backtest::{self, Scope};
use moon_core::db::backtest_sets::{self as store, SetRule};
use moon_core::db::tuner::ticks::tapes::{Tape, TapeList};
use moon_core::market::kline_cache::KlineCache;
use moon_core::market::trade_replay::Coverage;

use super::super::sets::head_of;
use super::plan::{Laid, Piece, Stretch, pieces_of};

/// Lay a set on the recorded tapes of the scope's exchange: a collection by the stretches it holds, a
/// rule by the tapes it lists as the page would play them. Blocks.
///
/// Args:
///     peers: The cores whose trades may be read: they tell which strategies fired on a tape.
pub(super) fn lay(
    file: &Path,
    scope: &Scope,
    set: i64,
    peers: &[u64],
    klines: Option<&KlineCache>,
) -> Result<Laid> {
    match &head_of(set)?.rule {
        Some(rule) => listed(file, scope, rule, peers, klines),
        None => held(file, scope, set),
    }
}

/// What a collection holds of the exchange.
fn held(file: &Path, scope: &Scope, set: i64) -> Result<Laid> {
    let all = store::stretches_of(set, (i64::MIN, i64::MAX))?;
    let (own, foreign): (Vec<_>, Vec<_>) =
        (all.into_iter()).partition(|of| *of.at.exchange == *scope.exchange_key);
    let select: Vec<Stretch> = (own.into_iter())
        .map(|of| Stretch {
            market: Some(of.at.market),
            from_ms: of.from_ms,
            to_ms: of.to_ms,
        })
        .collect();
    let from = select.iter().map(|of| of.from_ms).min();
    let to = select.iter().map(|of| of.to_ms).max();
    let (from, to) =
        (from.zip(to)).context("that collection holds nothing of the core's exchange")?;
    let pieces = pieces_of(backtest::tapes(file, scope, (from, to + 1))?, &select);
    let mut there: HashMap<&str, Vec<(i64, i64)>> = HashMap::new();
    for Piece { tape, trade } in &pieces {
        there.entry(&tape.market).or_default().push(*trade);
    }
    let there: HashMap<&str, Coverage> = (there.into_iter())
        .map(|(market, spans)| (market, Coverage::from_spans(spans)))
        .collect();
    let is_whole = |of: &&Stretch| {
        let market = of.market.as_deref().unwrap_or_default();
        (there.get(market)).is_some_and(|there| there.contains((of.from_ms, of.to_ms)))
    };
    let lost = select.len() - select.iter().filter(is_whole).count();
    let mut note = Vec::new();
    if !foreign.is_empty() {
        note.push(format!(
            "{} stretches of other exchanges are left out",
            foreign.len()
        ));
    }
    if lost > 0 {
        note.push(format!(
            "{lost} stretches are not in the run, or not whole: their market is quoted in another currency than the core trades in, or the tape file no longer holds them"
        ));
    }
    Ok(Laid {
        pieces,
        note: (!note.is_empty()).then(|| note.join("; ")),
    })
}

/// The tapes a rule lists, but for the markets it leaves unplayed.
fn listed(
    file: &Path,
    scope: &Scope,
    rule: &SetRule,
    peers: &[u64],
    klines: Option<&KlineCache>,
) -> Result<Laid> {
    let tapes = backtest::tapes(file, scope, (0, i64::MAX))?;
    let is_off = |tape: &Tape| {
        (rule.off.iter()).any(|at| *at.exchange == *tape.exchange_key && *at.market == *tape.market)
    };
    let lists = rule.lists();
    let mut list = if rule.kinds.is_empty() {
        TapeList::unmarked(tapes)
    } else {
        backtest::with_trades(tapes, scope, peers.to_vec())?
    };
    let mut tapes = std::mem::take(&mut list.tapes);
    tapes.retain(|tape| {
        let badges = list.badges(tape);
        let fired = |kind| badges.iter().any(|badge| badge.kind == kind);
        !is_off(tape) && lists(&tape.exchange_key, &tape.coin, &fired)
    });
    let mut note = Vec::new();
    if rule.exchanges.is_empty() || rule.exchanges.iter().any(|of| **of != *scope.exchange_key) {
        note.push(
            "the rule is not of the core's exchange alone, and only its tapes are run".to_owned(),
        );
    }
    if rule.whole {
        let klines = klines.context("the candles of the set's tapes cannot be read")?;
        let btc = scope.btc.as_deref();
        let btc = btc.context(
            "the set asks for every candle a run looks back on, and the core lists no BTC market to read them of",
        )?;
        let listed = tapes.len();
        tapes = whole(tapes, scope, btc, klines);
        if tapes.len() < listed {
            note.push(format!(
                "{} tapes are left out for want of candles, which the rule asks for; a run by select fetches them",
                listed - tapes.len()
            ));
        }
    }
    ensure!(
        !tapes.is_empty(),
        "that set lists nothing on the core's exchange; {}",
        note.join("; ")
    );
    let all = [Stretch {
        market: None,
        from_ms: i64::MIN,
        to_ms: i64::MAX,
    }];
    Ok(Laid {
        pieces: pieces_of(tapes, &all),
        note: (!note.is_empty()).then(|| note.join("; ")),
    })
}

/// The tapes with every candle a run looks back on, the coin's own and BTC's.
fn whole(tapes: Vec<Tape>, scope: &Scope, btc: &str, klines: &KlineCache) -> Vec<Tape> {
    let spans = |tapes: &[&Tape]| -> Vec<(i64, i64)> {
        tapes
            .iter()
            .map(|tape| (tape.from_ms, tape.to_ms))
            .collect()
    };
    let key = &scope.exchange_key;
    let is_there = |lack: Option<Vec<(i64, i64)>>| lack.is_some_and(|lack| lack.is_empty());
    let mut by_market: BTreeMap<&str, Vec<&Tape>> = BTreeMap::new();
    for tape in &tapes {
        by_market.entry(&tape.market).or_default().push(tape);
    }
    let mut out = Vec::new();
    for (market, tapes) in by_market {
        let spans = spans(&tapes);
        let own = lacking_candles(klines, key, market, &spans, false);
        let beside = match market == btc {
            true => vec![Some(Vec::new()); spans.len()],
            false => lacking_candles(klines, key, btc, &spans, true),
        };
        let held = own
            .into_iter()
            .map(is_there)
            .zip(beside.into_iter().map(is_there));
        let there = tapes.into_iter().zip(held);
        out.extend(
            there
                .filter(|(_, held)| held.0 && held.1)
                .map(|(tape, _)| tape.clone()),
        );
    }
    out
}

#[cfg(test)]
mod tests;
