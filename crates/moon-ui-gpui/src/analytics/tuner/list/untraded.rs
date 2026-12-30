//! The strategies the report has no trade of: a strategy made a minute ago, or one that did not
//! trade in the period. The "Backtest" page runs a strategy over the recorded tapes and needs no
//! trade of its own, so its list shows these too, under the ones that traded, and they are picked
//! the same way. No other page of the tuner has anything to show for them.
//!
//! They come off the strategies store, read when the scope or the store moves
//! ([`AnalyticsView::ensure_untraded`]). Which of them have a row in the report by now is told when
//! the list is laid out ([`UntradedRows::of`]): a strategy that trades becomes an ordinary row under
//! the same key, and whatever was picked by it stays picked.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{App, Context};
use moon_core::db::analytics::GroupStat;
use moon_core::db::{CoreNames, SideFilter};
use moon_core::strat_db;
use moon_core::strat_db::stats::{LiveStrategy, live_strategies};
use moon_core::strategy_query::StrategyQuery;

use super::super::super::AnalyticsView;
use super::super::super::bg::ReadLane;
use super::super::StratMode;
use super::super::ticks::axis::TicksAxis;
use super::{MAX_ROWS, METRIC_COLS, SORT_NAME, VisibleKey, conditions, sort_rows};

/// A strategy as the page picks it: its row key and its name.
type Pick = (String, String);

/// A choice of strategies: the anchor and the ones picked beside it.
type Choice = (Option<Pick>, Vec<Pick>);

/// The strategies with no trade that the page lists, and what of the choice waits for it.
#[derive(Default)]
pub(in crate::analytics) struct Untraded {
    /// Every live strategy of the scope, the ones that traded among them.
    rows: Arc<[GroupStat]>,
    /// What the last read was started for.
    asked: Option<Scope>,
    /// Whether it is still out, and its number: an answer to an earlier one is of a scope left
    /// behind.
    is_reading: bool,
    seq: u64,
    /// The choice as it stood on "Backtest", while another page goes without the strategies it has
    /// nothing to show for.
    parked: Option<Choice>,
    /// Whether they are still to be left out, for want of the report.
    owes_parking: bool,
    /// The choice the other pages had when "Backtest" came.
    others_had: Option<Choice>,
    /// Whether they have dropped what they held of it since.
    are_others_retired: bool,
}

/// What a read of the store is of.
struct Scope {
    cores: Vec<u64>,
    side: SideFilter,
    mask: String,
    names: CoreNames,
    /// The store's write generation.
    written: u64,
}

/// The list's own filters over the strategies with no trade.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::analytics) struct UntradedRows {
    /// The rows to draw, in order.
    pub(super) idx: Vec<usize>,
    /// How many more "Enabled only" keeps out.
    pub(super) disabled: usize,
}

impl UntradedRows {
    /// Pick out and order the strategies the report has no row for.
    ///
    /// A numeric condition is about the figures of trades, and keeps none of them. For the same
    /// reason a sort by such a figure leaves them in the order of their names.
    pub(super) fn of(rows: &[GroupStat], traded: &[GroupStat], key: &VisibleKey) -> Self {
        let mut out = Self::default();
        if rows.is_empty() || conditions::any_applied(&key.conditions) {
            return out;
        }
        let traded: HashSet<&str> = traded.iter().map(|row| row.key.as_str()).collect();
        let query = StrategyQuery::parse(&key.search);
        for (at, row) in rows.iter().enumerate() {
            let is_asked = key.kind.as_ref().is_none_or(|kind| *kind == row.kind)
                && query.matches(&row.name)
                && key.lists.keeps(row);
            if !is_asked || traded.contains(row.key.as_str()) {
                continue;
            }
            if key.active_only && row.alive != Some(2) {
                out.disabled += 1;
            } else {
                out.idx.push(at);
            }
        }
        let of_trades =
            |by: &str| (METRIC_COLS.iter()).any(|column| column.key == by && column.is_of_trades());
        let (by, desc) = match &key.sort {
            Some((by, desc)) if !of_trades(by) => (by.as_str(), *desc),
            _ => (SORT_NAME, false),
        };
        sort_rows(rows, key, by, desc, &mut out.idx);
        out
    }

    /// The rows that are drawn.
    pub(super) fn drawn(&self) -> &[usize] {
        &self.idx[..self.idx.len().min(MAX_ROWS)]
    }

    /// How many lines they take in the list: the rows, and the word on the ones that are kept out.
    pub(super) fn lines(&self) -> usize {
        self.drawn().len() + usize::from(self.disabled > 0)
    }
}

/// A live strategy as a row of the list, with no figure at all.
fn row_of(strategy: LiveStrategy, names: &CoreNames) -> GroupStat {
    let head = strategy.head;
    let is_named = !head.name.trim().is_empty();
    GroupStat {
        key: format!("{}@{}", head.strategy_id, head.core_uid),
        name: if is_named {
            head.name
        } else {
            head.strategy_id.to_string()
        },
        name_is_id: !is_named,
        kind: head.kind,
        core: names.resolve(head.core_uid, "").to_string(),
        cores_n: 1,
        alive: Some(if strategy.checked { 2 } else { 1 }),
        lastedit: strategy.last_edit,
        bl: strategy.blacklist,
        wl: strategy.whitelist,
        ..GroupStat::default()
    }
}

/// The choice without the strategies the report has no row for, or `None` where it has one for each.
fn without_untraded(anchor: &Option<Pick>, extra: &[Pick], traded: &[GroupStat]) -> Option<Choice> {
    let traded: HashSet<&str> = traded.iter().map(|row| row.key.as_str()).collect();
    let has = |pick: &&Pick| traded.contains(pick.0.as_str());
    if anchor.iter().chain(extra).all(|pick| has(&pick)) {
        return None;
    }
    let mut kept = anchor.iter().chain(extra).filter(has).cloned();
    Some((kept.next(), kept.collect()))
}

impl AnalyticsView {
    /// The live strategies the list on screen adds its rows from: none off "Backtest".
    pub(super) fn untraded_source(&self) -> &[GroupStat] {
        if self.strat_mode == StratMode::Backtest {
            &self.untraded.rows
        } else {
            &[]
        }
    }

    /// The configured cores the window's filter leaves in. A core the terminal no longer has may
    /// still have trades in the report, but nothing of it can be run.
    fn untraded_cores(&self, cx: &App) -> Vec<u64> {
        let picked = (self.core_filter_pinned() || !self.sel_cores.is_empty())
            .then(|| self.cores_selected());
        let hidden = self.hidden_core_ids().unwrap_or_default();
        let servers = self.backend.read(cx).config.servers.iter();
        servers
            .map(|server| server.id)
            .filter(|id| match &picked {
                Some(picked) => picked.contains(id),
                None => !hidden.contains(id),
            })
            .collect()
    }

    /// Read the live strategies again if the scope or the store has moved since the last read.
    /// While the page is not on screen nothing is read. A store written many times over is read once
    /// at a time.
    pub(in crate::analytics) fn ensure_untraded(&mut self, cx: &mut Context<Self>) {
        if !self.axis_on_screen(TicksAxis::Backtest) {
            return;
        }
        let cores = self.untraded_cores(cx);
        let written = strat_db::generation();
        let is_same_scope = self.untraded.asked.as_ref().is_some_and(|asked| {
            asked.cores == cores
                && asked.side == self.side
                && asked.mask == self.strategy_mask_applied
                && asked.names == self.core_names
        });
        let is_current =
            (self.untraded.asked.as_ref()).is_some_and(|asked| asked.written == written);
        if is_same_scope && (self.untraded.is_reading || is_current) {
            return;
        }
        if !is_same_scope {
            self.lay_untraded(Arc::default());
        }
        let (side, mask, names) = (
            self.side,
            self.strategy_mask_applied.clone(),
            self.core_names.clone(),
        );
        self.untraded.asked = Some(Scope {
            cores: cores.clone(),
            side,
            mask: mask.clone(),
            names: names.clone(),
            written,
        });
        self.untraded.is_reading = true;
        self.untraded.seq += 1;
        let seq = self.untraded.seq;
        self.spawn_latest_db(
            &[ReadLane::Untraded],
            false,
            cx,
            move || {
                let query = StrategyQuery::parse(&mask);
                let is_in = |of: &LiveStrategy| {
                    let is_side = match side {
                        SideFilter::All => true,
                        SideFilter::Long => !of.head.is_short,
                        SideFilter::Short => of.head.is_short,
                    };
                    is_side && query.matches(&of.head.name)
                };
                live_strategies(&cores).map(|all| {
                    let rows = all.into_iter().filter(is_in);
                    rows.map(|of| row_of(of, &names)).collect::<Arc<[_]>>()
                })
            },
            move |this, read, cx| {
                if this.untraded.seq != seq {
                    return;
                }
                this.untraded.is_reading = false;
                match read {
                    Ok(rows) => this.lay_untraded(rows),
                    Err(cause) => log::warn!("analytics: strategies with no trade: {cause}"),
                }
                cx.notify();
                this.ensure_untraded(cx);
            },
        );
    }

    /// Put the strategies in the list, and drop what was measured over the ones before.
    fn lay_untraded(&mut self, rows: Arc<[GroupStat]>) {
        self.untraded.rows = rows;
        self.strat_visible = None;
        self.strat_core_w = None;
    }

    /// Go from "Backtest" to another page, or back, with the choice each can show.
    ///
    /// The other pages are of the report's trades: a strategy without any leaves the choice there.
    /// It comes back with the page, together with what was counted over it, unless something else has
    /// been picked meanwhile.
    pub(in crate::analytics::tuner) fn carry_choice(&mut self, from: StratMode) {
        let here = self.strat_mode;
        if from != StratMode::Backtest && here != StratMode::Backtest {
            return;
        }
        // The core column is as wide as the names of the list on screen.
        self.strat_core_w = None;
        if from == StratMode::Backtest {
            self.untraded.owes_parking = true;
            self.park_untraded();
            return;
        }
        if std::mem::take(&mut self.untraded.owes_parking) {
            // Nothing had been left out yet.
            return;
        }
        self.untraded.others_had = Some((self.sel_strategy.clone(), self.sel_extra.clone()));
        self.untraded.are_others_retired = false;
        if let Some((anchor, extra)) = self.untraded.parked.take() {
            (self.sel_strategy, self.sel_extra) = (anchor, extra);
        }
    }

    /// Leave out of the choice what the report has no trade of, once off "Backtest". While the report
    /// is being read it is not known which: then it is owed, and is done before the page reads
    /// anything over the choice.
    pub(in crate::analytics::tuner) fn park_untraded(&mut self) {
        if !self.untraded.owes_parking {
            return;
        }
        let Some(report) = self.strategy_data.data() else {
            return;
        };
        self.untraded.owes_parking = false;
        let kept = without_untraded(&self.sel_strategy, &self.sel_extra, &report.strategies);
        if let Some((anchor, extra)) = kept {
            self.untraded.parked = Some((
                std::mem::replace(&mut self.sel_strategy, anchor),
                std::mem::replace(&mut self.sel_extra, extra),
            ));
        }
        // What the other pages hold, an edit or a search under way, is of the choice they had last.
        let Some((anchor, extra)) = self.untraded.others_had.take() else {
            return;
        };
        if anchor != self.sel_strategy {
            self.time_tuner.change_strategy();
        }
        let is_other = anchor != self.sel_strategy || extra != self.sel_extra;
        if is_other && !self.untraded.are_others_retired {
            self.retire_report_axes();
        } else if self.untraded.parked.is_some() {
            // A search that ended meanwhile has read its figures over the choice of "Backtest".
            self.tuner.mark_report_stale();
            self.time_tuner.mark_report_stale();
            self.coins.mark_report_stale();
            self.ticks[TicksAxis::Model].dirty = true;
        }
    }

    /// The choice was changed by hand and every page has dropped what it held of the one before: there
    /// is nothing to come back to.
    pub(in crate::analytics::tuner) fn forget_parked_choice(&mut self) {
        self.untraded.parked = None;
        self.untraded.are_others_retired = true;
    }
}

#[cfg(test)]
mod tests;
