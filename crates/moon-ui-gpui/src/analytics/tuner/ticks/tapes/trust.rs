//! The one line of trust: how many of the strategies' own trades on the played tapes the library
//! repeats under the settings of their day. It is counted after the figures, never before them, and
//! holds nothing back. The settings of those days are kept beside today's ([`Was`]): the figures are
//! of today's, and trades made with others are no measure of them.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use gpui::Context;
use moon_backtest::tuner::input::tells_ticker;
use moon_backtest::tuner::{Backtest, DealRun, Inputs, Missing, Profile, Trust};
use moon_core::automation::candles::venue_of_key;
use moon_core::db::tuner::StrategyValuesReader;
use moon_core::db::tuner::threshold_search::SearchHandle;
use moon_core::db::tuner::ticks::params::{ParamGroup, ParamKind, TICK_PARAMS};
use moon_core::db::tuner::ticks::{Deal, DealKey, quotes, zone_minutes_at};
use moon_core::db::{ReadCancellation, current_read_cancellation};
use moon_core::market::trade_replay::Coverage;

use super::super::axis::TicksAxis;
use super::super::sections::{GridSection, RowRole};
use super::ground::Ground;
use super::load::interrupted;
use super::state::{Play, TrustState, key_of};
use crate::analytics::AnalyticsView;
use crate::analytics::bg::ReadLane;

#[cfg(test)]
mod tests;

/// A strategy's values by field name.
type Values = HashMap<String, String>;

/// A strategy by its id and core.
type StrategyId = (i64, u64);

/// The settings the strategies' own trades on the played tapes were made with.
#[derive(Clone, Debug, Default)]
pub(super) struct Was {
    /// Of each strategy that traded, those most of its trades were made with, field by field, and
    /// how many trades that are.
    usual: HashMap<StrategyId, (usize, Values)>,
    /// Those of them that are others today, the strategy with the most trades first.
    pub(super) moved: Vec<(StrategyId, Vec<Moved>)>,
}

/// A field whose value was another.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Moved {
    pub(super) key: String,
    pub(super) was: String,
    pub(super) now: String,
}

/// A value as it is compared and shown: `15.0` is `15`.
fn plain(value: &str) -> String {
    match value.trim().parse::<f64>() {
        Ok(number) => number.to_string(),
        Err(_) => value.trim().to_string(),
    }
}

impl Was {
    /// Of some trades and the values each was made with; one whose values could not be read tells
    /// nothing.
    fn of<'a>(made: impl Iterator<Item = (StrategyId, &'a Values)>) -> Self {
        let mut seen: HashMap<StrategyId, Vec<&Values>> = HashMap::new();
        for (strategy, values) in made {
            seen.entry(strategy).or_default().push(values);
        }
        let usual = |trades: Vec<&Values>| {
            let mut counts: HashMap<&String, HashMap<&String, usize>> = HashMap::new();
            for (key, value) in trades.iter().copied().flatten() {
                *counts.entry(key).or_default().entry(value).or_default() += 1;
            }
            let of = trades.len();
            let values = counts.into_iter().filter_map(|(key, values)| {
                let told: usize = values.values().sum();
                let (value, n) = values.into_iter().max_by_key(|&(value, n)| (n, value))?;
                // A trade without the field had it at its default.
                (n >= of - told).then(|| (key.clone(), value.clone()))
            });
            (of, values.collect())
        };
        Self {
            usual: (seen.into_iter())
                .map(|(strategy, trades)| (strategy, usual(trades)))
                .collect(),
            moved: Vec::new(),
        }
    }

    /// Compare them with the strategies of today.
    ///
    /// Args:
    ///     grid: The fields that can change a run, as the page lists them.
    ///     defaults: What a number left out of a strategy is, by its lowercase name.
    fn beside(&mut self, plays: &[Play], grid: &[GridSection], defaults: &HashMap<String, f64>) {
        // What places the entry first, in the model's own order; then the rest of the entry.
        let mut keys: Vec<(bool, usize, &str, bool)> =
            (grid.iter().flat_map(|section| &section.rows))
                .map(|row| {
                    let known = TICK_PARAMS.iter().position(|param| param.key == row.key);
                    let (is_entry, is_switch) = match row.role {
                        RowRole::Knob(param) => (
                            param.group == ParamGroup::Entry,
                            param.kind == ParamKind::Bool,
                        ),
                        _ => (false, false),
                    };
                    let place = known.unwrap_or(usize::MAX);
                    (!is_entry, place, row.key.as_str(), is_switch)
                })
                .collect();
        keys.sort_by_key(|&(rest, place, ..)| (rest, place));
        let told = |values: &Values, key: &str, is_switch: bool| {
            let default = || defaults.get(&key.to_ascii_lowercase()).copied();
            match values.get(key) {
                Some(value) => plain(value),
                // As a strategy spells a switch.
                None if is_switch => if default() == Some(1.0) { "YES" } else { "NO" }.to_string(),
                None => default()
                    .map(|number| number.to_string())
                    .unwrap_or_default(),
            }
        };
        let mut moved: Vec<_> = (plays.iter())
            .filter_map(|play| {
                let of = (play.strategy_id, play.core_uid);
                let (trades, usual) = self.usual.get(&of)?;
                let fields: Vec<Moved> = (keys.iter())
                    .map(|&(_, _, key, is_switch)| Moved {
                        key: key.to_string(),
                        was: told(usual, key, is_switch),
                        now: told(&play.tested.own, key, is_switch),
                    })
                    .filter(|field| field.was != field.now)
                    .collect();
                (!fields.is_empty()).then_some((*trades, of, fields))
            })
            .collect();
        moved.sort_by_key(|&(trades, ..)| std::cmp::Reverse(trades));
        self.moved = (moved.into_iter())
            .map(|(_, of, fields)| (of, fields))
            .collect();
    }
}

/// The strategies' own trades that lie whole on the tapes `played`, each with its tape.
fn own_trades(ground: &Ground, played: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let list = &ground.listed.list;
    let mut seen: HashSet<usize> = HashSet::new();
    (played.iter())
        .flat_map(|&(at, play)| {
            let (tape, play) = (&list.tapes[at], &ground.plays[play]);
            let part = &ground.listed.keys[at];
            (tape.marks.iter())
                .copied()
                .filter(|&mark| {
                    let deal = &list.deals.deals[mark];
                    (deal.strategy_id, deal.core_uid) == (play.strategy_id, play.core_uid)
                        && part.from_ms <= deal.buy_ms
                        && deal.close_ms <= part.to_ms
                })
                .map(move |mark| (mark, at))
        })
        .filter(|&(mark, _)| seen.insert(mark))
        .collect()
}

/// Run the trades under the settings of their day, and tell those settings. Off the UI thread.
fn judge(ground: Ground, own: Vec<(usize, usize)>, fields: &[String]) -> (Trust, Was) {
    let token = current_read_cancellation();
    let control = SearchHandle::new();
    let ground = ground.with_round_trips();
    let list = &ground.listed.list;
    let mut on: HashMap<DealKey, usize> = HashMap::new();
    let deals: Vec<Deal> = (own.into_iter())
        .map(|(mark, at)| {
            let deal = &list.deals.deals[mark];
            on.insert(deal.key(), at);
            let key = &ground.listed.keys[at];
            let ticker = venue_of_key(&key.exchange_key).is_some_and(tells_ticker);
            Deal {
                round_trip_ms: ground.round_trips.get(&deal.core_uid).copied().flatten(),
                quotes: ticker
                    .then(|| quotes::read_for(&key.exchange_key, &key.market, deal))
                    .flatten(),
                ..deal.clone()
            }
        })
        .collect();
    let reader = StrategyValuesReader::new();
    let read: Vec<Option<Values>> = (deals.iter())
        .map(|deal| {
            let core = Some(deal.core_uid);
            reader.values_at(deal.strategy_id, core, deal.buy_ms, fields)
        })
        .collect();
    let made = deals.iter().zip(&read);
    let was =
        Was::of(made.filter_map(|(deal, values)| {
            Some(((deal.strategy_id, deal.core_uid), values.as_ref()?))
        }));
    let values: Vec<Values> = read.into_iter().map(Option::unwrap_or_default).collect();
    let load = |deal: &Deal| {
        if token.as_ref().is_some_and(ReadCancellation::is_cancelled) {
            control.cancel();
            return Err(Missing::Candles);
        }
        let at = *on.get(&deal.key()).ok_or(Missing::WholeTape)?;
        let (tape, key) = (&list.tapes[at], &ground.listed.keys[at]);
        DealRun::new(&Inputs {
            deal,
            venue: venue_of_key(&key.exchange_key),
            ticks: &ground.prints(tape)?,
            covered: &Coverage::one((tape.from_ms, tape.to_ms)),
            history: &ground.history(&key_of(tape))?,
            profile: &Profile {
                timezone_minutes: zone_minutes_at(&list.deals.axis, deal.core_uid, deal.buy_ms),
                ..Profile::default()
            },
        })
    };
    let asked: Vec<_> = deals.iter().zip(&values).collect();
    // Of several trades side by side each knows its place by the others.
    let backtest = Backtest::new(ground.library, &list.deals.deals, load);
    (backtest.trust(&asked, &control), was)
}

impl AnalyticsView {
    /// Check the library against the strategies' own trades on the tapes just counted, unless it is
    /// known.
    ///
    /// Args:
    ///     ground: What they were counted on.
    ///     at: The tapes, each with a strategy that played on it.
    pub(super) fn start_trust(
        &mut self,
        ground: Ground,
        at: &[(usize, usize)],
        cx: &mut Context<Self>,
    ) {
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        let own = own_trades(&ground, at);
        let mut hasher = DefaultHasher::new();
        for (mark, tape) in &own {
            // A core connected since may size what was refused.
            (ground.has_core(&ground.listed.keys[*tape].exchange_key)).hash(&mut hasher);
            ground.listed.list.deals.deals[*mark]
                .key()
                .hash(&mut hasher);
        }
        let sig = hasher.finish();
        if own.is_empty() {
            tapes.trust = TrustState::Known(sig, Trust::default());
            tapes.was = Was::default();
            return;
        }
        if matches!(tapes.trust, TrustState::Known(known, _) if known == sig) {
            // The trades are the same; the settings of today may not be.
            self.compare_was(cx);
            return;
        }
        tapes.trust = TrustState::Running;
        let (seq, fields) = (tapes.count_seq, Arc::clone(&tapes.fields));
        self.spawn_latest_db(
            &[ReadLane::TapesRun],
            false,
            cx,
            move || {
                let trust = judge(ground, own, &fields);
                (!interrupted()).then_some(trust)
            },
            move |this, judged, cx| {
                let tapes = &mut this.ticks[TicksAxis::Backtest].tapes;
                if tapes.count_seq != seq {
                    return;
                }
                match judged {
                    Some((trust, was)) => {
                        tapes.trust = TrustState::Known(sig, trust);
                        tapes.was = was;
                        this.compare_was(cx);
                    }
                    None => tapes.trust = TrustState::None,
                }
                cx.notify();
            },
        );
    }

    /// Lay the settings of the trades beside those the figures were just counted with.
    pub(super) fn compare_was(&mut self, cx: &Context<Self>) {
        let defaults = self.filter_defaults(cx);
        let state = &mut self.ticks[TicksAxis::Backtest];
        if let Some(data) = state.data.data() {
            let tapes = &mut state.tapes;
            tapes.was.beside(&tapes.plays, &data.grid, &defaults);
        }
    }
}
