//! What the weights of the sets are told with: the questions before a deleting and a cleaning, and what
//! came of one. Every figure of a question is one of [`Figures`], so what is promised is what goes.

use moon_core::market::tape_weights::{Cleaned, Figures, Snapshot};
use moon_core::market::trade_replay::trade_cache::CompactFail;
use rust_i18n::t;

/// How many sets a sentence names before it says how many more there are.
const NAMES: usize = 3;

const DAY_MS: i64 = 86_400_000;

pub(super) fn size(bytes: i64) -> String {
    moon_tg::size_text(bytes.max(0) as u64)
}

/// How long stretches are together: whole days from two up.
pub(super) fn length(ms: i64) -> String {
    match ms / DAY_MS {
        0 | 1 => super::super::rows::time_text(ms),
        days => t!("backtest_manage.days", n = days).to_string(),
    }
}

/// That the file keeps its length for now, where it does.
fn keeps_length(figures: &Figures) -> Option<String> {
    (!figures.gives_back).then(|| t!("backtest_manage.keeps_length").to_string())
}

/// What deleting a collection does, for the question before it.
///
/// Args:
///     name_of: What a collection is called.
pub(in crate::analytics::tuner::ticks::tapes) fn delete(
    id: i64,
    name_of: impl Fn(i64) -> Option<String>,
    now: &Snapshot,
) -> String {
    let mut out = Vec::new();
    let weight = now.figures.as_ref().and_then(|figures| {
        let weight = figures.collections.get(&id)?;
        Some((figures, weight))
    });
    match weight {
        Some((figures, weight)) => {
            out.push(match weight.freed {
                0 => t!("backtest_manage.delete.frees_none").to_string(),
                freed => t!("backtest_manage.delete.frees", size = size(freed)).to_string(),
            });
            let stays = weight.bytes - weight.freed;
            if stays > 0 {
                let own = t!("backtest_manage.your_trades").to_string();
                let trades = (weight.trades > 0).then_some(own);
                let sets = weight.shared.iter().filter(|(_, bytes)| **bytes > 0);
                let sets = sets.filter_map(|(id, _)| name_of(*id));
                let sets = sets.map(|name| t!("backtest_manage.quoted", name = name).to_string());
                let mut who: Vec<String> = trades.into_iter().chain(sets).collect();
                let more = who.len().saturating_sub(NAMES);
                if more > 0 {
                    who.truncate(NAMES);
                    who.push(t!("backtest_manage.delete.more", n = more).to_string());
                }
                let who = who.join(", ");
                let stays = t!(
                    "backtest_manage.delete.stays",
                    size = size(stays),
                    who = who
                );
                out.push(stays.to_string());
            }
            out.extend(keeps_length(figures).filter(|_| weight.freed > 0));
        }
        None => out.push(match &now.failed {
            Some(error) => t!("backtest_manage.failed", error = error).to_string(),
            None => t!("backtest_manage.delete.counting").to_string(),
        }),
    }
    out.push(t!("backtest_manage.delete.back").to_string());
    out.join("\n\n")
}

/// What a cleaning does, for the question before it.
///
/// Args:
///     undo: The set deleted last, which could be brought back until now.
pub(super) fn clean(figures: &Figures, undo: Option<&str>) -> String {
    let mut out = vec![t!("backtest_manage.clean.body").to_string()];
    out.extend(undo.map(|name| t!("backtest_manage.clean.undo", name = name).to_string()));
    out.extend(keeps_length(figures));
    out.join("\n\n")
}

/// What a cleaning came to, and whether it is trouble.
pub(super) fn cleaned(done: &Cleaned) -> (String, bool) {
    let freed = size(done.freed);
    match done.shortened {
        Ok(()) => (
            t!("backtest_manage.cleaned", size = freed).to_string(),
            false,
        ),
        Err(CompactFail::NoRoom) => (
            t!("backtest_manage.cleaned_no_room", size = freed).to_string(),
            true,
        ),
        Err(_) => (
            t!("backtest_manage.cleaned_later", size = freed).to_string(),
            true,
        ),
    }
}

#[cfg(test)]
mod tests;
