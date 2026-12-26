//! The saved sets (`moon_core::db::backtest_sets`) over the list: what choosing one does to the
//! page, and how many coins each of them holds of the page's period.
//!
//! The page's list of the period is read once, whatever set is chosen ([`TapesState::base`]). A rule
//! puts its filters on the page, where they are seen and can be changed: the page is then of a
//! changed rule, and the set keeps what it holds until it is told to take the change. A collection
//! replaces the rows themselves: they are the stretches it holds ([`cut_of`]). Neither moves the
//! page's period.
//!
//! The database is read and written off the UI thread, the counts with it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{AppContext as _, Context, ScrollHandle, Window};
use moon_backtest::tuner::tapes::TapeKey;
use moon_core::db::backtest_sets::{
    self as store, Held, Made, SetHead, SetMarket, SetRule, Stretch,
};
use moon_core::db::tuner::ticks::Deal;
use moon_core::db::tuner::ticks::tapes::{Place, Tape, TapeList, mark_tapes, read_tapes};
use moon_core::symbol::coin_match_key;

use super::super::axis::TicksAxis;
use super::load::interrupted;
use super::sets_panel::Naming;
use super::state::{Cut, Listed, TapesState, key_of};
use super::tree::{CoinKey, LookBack, Off, Start, coin_of, start_of};
use crate::analytics::AnalyticsView;
use crate::analytics::bg::ReadLane;
use crate::analytics::period::Period;
use crate::load_state::LoadState;

/// What the list is of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Chosen {
    /// Everything the store holds of the period.
    #[default]
    All,
    /// That of it a run has every candle for.
    Whole,
    Set(i64),
}

/// How much of the period a set holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Size {
    pub(super) coins: usize,
    pub(super) stretches: usize,
}

/// What a set that holds nothing of the period holds at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Beyond {
    pub(super) coins: usize,
    /// Its first moment and its last one, Unix ms.
    pub(super) reach: (i64, i64),
}

/// The sets as the page holds them.
#[derive(Default)]
pub(in crate::analytics::tuner) struct SetsState {
    pub(super) heads: Vec<SetHead>,
    pub(super) chosen: Chosen,
    /// How much each holds of the period, as far as it is known.
    pub(super) sizes: HashMap<Chosen, Size>,
    /// How much each collection holds, whenever it was.
    pub(super) totals: HashMap<i64, Held>,
    /// What the collections that conditions cut were cut by.
    pub(super) made: HashMap<i64, Made>,
    /// Of how many of a set's tapes in the period every candle is there, of how many it is known;
    /// counted while the sets are unfolded.
    pub(super) fives: HashMap<Chosen, (usize, usize)>,
    /// Of the chosen set, when it holds nothing of the period.
    pub(super) beyond: Option<Beyond>,
    /// The set whose name is being typed.
    pub(super) naming: Option<Naming>,
    /// The one deleted last, and whether it was the chosen one.
    pub(super) deleted: Option<(SetHead, bool)>,
    /// What the last action came to, and whether it failed.
    pub(super) said: Option<(String, bool)>,
    /// Why the sets, or the rows of the chosen one, could not be read the last time.
    unread: Option<String>,
    unlaid: Option<String>,
    /// Where the column of them is scrolled to.
    pub(super) scroll: ScrollHandle,
    /// Moves with every reading of a collection's rows and of the counts.
    cut_seq: u64,
    count_seq: u64,
}

impl SetsState {
    /// Whether a saved set is chosen.
    pub(super) fn is_set(&self) -> bool {
        matches!(self.chosen, Chosen::Set(_))
    }

    /// The line under the sets, and whether it tells of a failure. A reading that failed comes
    /// before what the last action came to: it is why there is nothing to see.
    pub(super) fn line(&self) -> Option<(&str, bool)> {
        let failed = self.unlaid.as_ref().or(self.unread.as_ref());
        let said = self.said.as_ref().map(|(text, bad)| (&**text, *bad));
        failed.map(|text| (&**text, true)).or(said)
    }

    /// Take a reading of the sets. One that failed leaves them as they were, and says so until the
    /// next one succeeds.
    fn take(&mut self, counted: anyhow::Result<Counted>) {
        match counted {
            Ok(Counted {
                heads,
                sizes,
                totals,
                made,
                fives,
                beyond,
            }) => {
                self.totals = totals;
                self.made = made;
                self.fives = fives;
                self.heads = heads;
                self.sizes = sizes;
                self.beyond = beyond;
                self.unread = None;
            }
            Err(cause) => {
                log::warn!("[x] tapes: the sets cannot be read: {cause:#}");
                self.unread = Some(super::sets_panel::failed(&cause));
            }
        }
    }

    /// The rows of a collection on their way are of a list that is being read again.
    pub(super) fn retire_cut(&mut self) {
        self.cut_seq = self.cut_seq.wrapping_add(1);
    }
}

/// The rows of a collection: each of its stretches with the tape it is a part of. One the store no
/// longer holds from end to end stands for itself and is marked gone.
///
/// Args:
///     of: The stretches, those that reach into the page's period.
///     held: The tapes the store holds in that period.
///     coin_of: The coin of a market, by exchange key and market.
pub(super) fn cut_of(
    of: &[Stretch],
    held: &[Tape],
    coin_of: impl Fn(&str, &str) -> String,
) -> (Vec<Tape>, Cut) {
    let mut by_market: HashMap<(&str, &str), Vec<&Tape>> = HashMap::new();
    for tape in held {
        let market = (&*tape.exchange_key, &*tape.market);
        by_market.entry(market).or_default().push(tape);
    }
    let mut rows: Vec<(Tape, (i64, i64), bool)> = Vec::with_capacity(of.len());
    for Stretch { at, from_ms, to_ms } in of {
        let (exchange, market) = (at.exchange.as_str(), at.market.as_str());
        let holds = |tape: &&&Tape| tape.from_ms <= *from_ms && *to_ms <= tape.to_ms;
        let tapes = by_market.get(&(exchange, market));
        let tape = tapes.and_then(|tapes| tapes.iter().find(holds));
        let gone = tape.is_none();
        let tape = tape.map_or_else(
            || Tape {
                exchange_key: exchange.into(),
                market: market.into(),
                coin: coin_of(exchange, market).into(),
                from_ms: *from_ms,
                to_ms: *to_ms,
                marks: Vec::new(),
            },
            |tape| (*tape).clone(),
        );
        rows.push((tape, (*from_ms, *to_ms), gone));
    }
    // As the store's own list is: the latest first.
    rows.sort_by(|(a, part, _), (b, other, _)| {
        ((b.from_ms, other.0).cmp(&(a.from_ms, part.0)))
            .then_with(|| a.exchange_key.cmp(&b.exchange_key))
            .then_with(|| a.market.cmp(&b.market))
    });
    let mut cut = Cut::default();
    let mut tapes = Vec::with_capacity(rows.len());
    for (tape, part, gone) in rows {
        tapes.push(tape);
        cut.parts.push(part);
        cut.gone.push(gone);
    }
    (tapes, cut)
}

/// The tapes a rule lists, by their places; `None` where the candles it asks about are not looked at
/// yet.
fn places_of(
    rule: &SetRule,
    listed: &Listed,
    fives: &HashMap<Start, LookBack>,
) -> Option<Vec<usize>> {
    if rule.whole && fives.is_empty() && !listed.list.tapes.is_empty() {
        return None;
    }
    let name = coin_match_key(&rule.coin);
    let passes = |at: usize, tape: &Tape| {
        let there =
            rule.exchanges.is_empty() || rule.exchanges.iter().any(|of| **of == *tape.exchange_key);
        let fired = || {
            listed.badges[at]
                .iter()
                .any(|badge| rule.kinds.contains(&badge.kind))
        };
        let whole = |held: &LookBack| held.is_whole();
        there
            && (rule.kinds.is_empty() || fired())
            && coin_match_key(&tape.coin).contains(&name)
            && (!rule.whole || fives.get(&start_of(&key_of(tape))).is_some_and(whole))
    };
    let tapes = listed.list.tapes.iter().enumerate();
    Some(
        tapes
            .filter_map(|(at, tape)| passes(at, tape).then_some(at))
            .collect(),
    )
}

/// How much a rule lists, with its first and last moment.
fn held_by(
    rule: &SetRule,
    listed: &Listed,
    fives: &HashMap<Start, LookBack>,
) -> Option<(Size, (i64, i64))> {
    let places = places_of(rule, listed, fives)?;
    let coins: HashSet<CoinKey> = places.iter().map(|&at| coin_of(&listed.keys[at])).collect();
    let mut reach = (i64::MAX, i64::MIN);
    for &at in &places {
        let tape = &listed.list.tapes[at];
        reach = (reach.0.min(tape.from_ms), reach.1.max(tape.to_ms));
    }
    let size = Size {
        coins: coins.len(),
        stretches: places.len(),
    };
    Some((size, reach))
}

/// What a count of the sets came to.
struct Counted {
    heads: Vec<SetHead>,
    sizes: HashMap<Chosen, Size>,
    totals: HashMap<i64, Held>,
    made: HashMap<i64, Made>,
    fives: HashMap<Chosen, (usize, usize)>,
    beyond: Option<Beyond>,
}

/// Of how many tapes every candle is there, of how many it is known.
fn whole_of<'a>(
    tapes: impl Iterator<Item = &'a Tape>,
    fives: &HashMap<Start, LookBack>,
) -> (usize, usize) {
    let known = tapes.filter_map(|tape| fives.get(&start_of(&key_of(tape))));
    known.fold((0, 0), |(whole, known), held| {
        (whole + usize::from(held.is_whole()), known + 1)
    })
}

/// What the sets are counted over.
struct Census<C, P> {
    base: Arc<Listed>,
    fives: HashMap<Start, LookBack>,
    /// The page's period, its first moment and the first after it, Unix ms.
    period: (i64, i64),
    chosen: Chosen,
    /// Whether the candles of every set are counted too: the unfolded sets tell of them.
    with_fives: bool,
    /// For a rule that has nothing in the period: how its tapes are read beyond it.
    q: moon_core::db::analytics::Query,
    coin_of: C,
    place: P,
}

impl<C, P> Census<C, P>
where
    C: Fn(&str, &str) -> String,
    P: FnMut(&Deal) -> Option<Place>,
{
    fn count(self) -> anyhow::Result<Counted> {
        let heads = store::heads()?;
        let held = store::held_in(self.period)?;
        let mut sizes = HashMap::new();
        let of_rule = |rule: &SetRule| held_by(rule, &self.base, &self.fives).map(|of| of.0);
        let whole = SetRule {
            whole: true,
            ..SetRule::default()
        };
        sizes.extend(of_rule(&SetRule::default()).map(|size| (Chosen::All, size)));
        sizes.extend(of_rule(&whole).map(|size| (Chosen::Whole, size)));
        for head in &heads {
            let size = match &head.rule {
                Some(rule) => of_rule(rule),
                None => Some(held.get(&head.id).map_or_else(Size::default, |held| Size {
                    coins: held.coins,
                    stretches: held.stretches,
                })),
            };
            sizes.extend(size.map(|size| (Chosen::Set(head.id), size)));
        }
        let empty = sizes.get(&self.chosen).is_some_and(|size| size.coins == 0);
        let chosen = heads
            .iter()
            .find(|head| Chosen::Set(head.id) == self.chosen);
        let totals = store::held_in((i64::MIN, i64::MAX))?;
        let made = store::made()?;
        let fives = match self.with_fives {
            true => self.fives_of(&heads)?,
            false => HashMap::new(),
        };
        let beyond = match chosen.filter(|_| empty) {
            Some(SetHead {
                rule: Some(rule), ..
            }) => self.beyond(rule)?,
            Some(head) => totals.get(&head.id).map(|held| Beyond {
                coins: held.coins,
                reach: held.reach,
            }),
            None => None,
        };
        Ok(Counted {
            heads,
            sizes,
            totals,
            made,
            fives,
            beyond,
        })
    }

    /// [`whole_of`] the tapes each set lists of the period.
    fn fives_of(&self, heads: &[SetHead]) -> anyhow::Result<HashMap<Chosen, (usize, usize)>> {
        let tapes = &self.base.list.tapes;
        let by_rule = |rule: &SetRule| {
            let places = places_of(rule, &self.base, &self.fives).unwrap_or_default();
            whole_of(places.into_iter().map(|at| &tapes[at]), &self.fives)
        };
        let whole = SetRule {
            whole: true,
            ..SetRule::default()
        };
        let mut out = HashMap::from([
            (Chosen::All, by_rule(&SetRule::default())),
            (Chosen::Whole, by_rule(&whole)),
        ]);
        for head in heads {
            let of = match &head.rule {
                Some(rule) => by_rule(rule),
                None => {
                    let of = store::stretches_of(head.id, self.period)?;
                    let (held, _) = cut_of(&of, tapes, |_, market| market.to_string());
                    whole_of(held.iter(), &self.fives)
                }
            };
            out.insert(Chosen::Set(head.id), of);
        }
        Ok(out)
    }

    /// Everything a rule holds, whenever it was.
    fn beyond(self, rule: &SetRule) -> anyhow::Result<Option<Beyond>> {
        // Whether the candles are held is asked of the period alone; where tapes without them are
        // there, the set is empty for want of candles and not of days.
        let rule = SetRule {
            whole: false,
            ..rule.clone()
        };
        let there = held_by(&rule, &self.base, &self.fives);
        if there.is_some_and(|(size, _)| size.coins > 0) {
            return Ok(None);
        }
        let tapes = read_tapes((0, i64::MAX), |exchange, market| {
            Some((self.coin_of)(exchange, market))
        });
        let tapes = tapes.unwrap_or_default();
        let list = if rule.kinds.is_empty() {
            TapeList::unmarked(tapes)
        } else {
            let marked = mark_tapes(tapes, &self.q, self.place);
            marked.map_err(|cause| anyhow::anyhow!("{cause:?}"))?
        };
        let held = held_by(&rule, &Listed::new(list), &HashMap::new());
        Ok(held.and_then(|(size, reach)| {
            (size.coins > 0).then_some(Beyond {
                coins: size.coins,
                reach,
            })
        }))
    }
}

impl TapesState {
    /// The chosen saved set.
    pub(super) fn set(&self) -> Option<&SetHead> {
        let Chosen::Set(id) = self.sets.chosen else {
            return None;
        };
        self.sets.heads.iter().find(|head| head.id == id)
    }

    /// The chosen set's id, when it is a collection.
    pub(super) fn collection(&self) -> Option<i64> {
        self.set()
            .filter(|head| head.rule.is_none())
            .map(|head| head.id)
    }

    /// The condition on the page as a rule. The exchanges are named as they are seen, the list's own
    /// too: a set is not of another market because another strategy is selected. What it
    /// names is sorted, so that two alike are equal.
    pub(super) fn rule(&self) -> SetRule {
        let (filter, own) = (self.filter(), self.own());
        let shown = self.shown();
        let exchanges = match self.picked(&own) {
            Some(picked) => picked.iter().map(|exchange| exchange.to_string()).collect(),
            None => (shown.exchanges.iter())
                .filter(|(exchange, _)| self.exchange_shown(exchange, &own))
                .map(|(exchange, _)| exchange.to_string())
                .collect(),
        };
        let mut off: Vec<SetMarket> = (self.tree.off.coins.iter())
            .map(|(exchange, market)| SetMarket {
                exchange: exchange.to_string(),
                market: market.to_string(),
            })
            .collect();
        off.sort_unstable();
        SetRule {
            exchanges,
            kinds: filter.kinds.iter().copied().collect(),
            coin: filter.coin.trim().to_string(),
            whole: filter.whole,
            off,
        }
    }

    /// Whether the page's condition is another than the chosen rule's.
    pub(super) fn is_changed(&self) -> bool {
        let rule = self.set().and_then(|head| head.rule.as_ref());
        rule.is_some_and(|rule| *rule != self.rule())
    }

    /// Choose what the list is of, with its condition. The exchanges the user picked wait under a
    /// saved set and are there again after it; a press on another of the rest lets them go.
    pub(super) fn choose(&mut self, chosen: Chosen) {
        let was_set = self.sets.is_set();
        self.sets.chosen = chosen;
        self.sets.beyond = None;
        if !was_set && !self.sets.is_set() {
            self.tree.filter.exchanges = None;
        }
        let rule = self.set().and_then(|head| head.rule.clone());
        self.take_rule(&rule.unwrap_or_else(|| SetRule {
            whole: chosen == Chosen::Whole,
            ..SetRule::default()
        }));
    }

    /// Put a condition on the page in place of the one there is.
    fn take_rule(&mut self, rule: &SetRule) {
        self.tree.off = Off {
            coins: (rule.off.iter())
                .map(|of| (of.exchange.as_str().into(), of.market.as_str().into()))
                .collect(),
            stretches: HashSet::new(),
        };
        self.set_filter(|filter| {
            filter.kinds = rule.kinds.iter().copied().collect();
            let named = rule
                .exchanges
                .iter()
                .map(|exchange| exchange.as_str().into());
            filter.of_set = (!rule.exchanges.is_empty()).then(|| named.collect());
            filter.coin = rule.coin.clone();
            filter.whole = rule.whole;
        });
    }

    /// The stretches the user means ([`TapesState::meant`]), as a set keeps them.
    pub(super) fn meant_stretches(&self) -> Vec<Stretch> {
        self.meant().into_iter().map(stretch_of).collect()
    }

    /// The tapes a rule lists over the page's period, the coins it leaves unchecked aside; `None`
    /// where what it asks about is not read: the list itself, the kinds that fired, the candles.
    pub(super) fn rule_stretches(&self, rule: &SetRule) -> Option<Vec<Stretch>> {
        let (base, marked) = self.base.as_ref().filter(|_| !self.base_behind)?;
        let fired = *marked && self.unmarked.is_none();
        if (!rule.kinds.is_empty() && !fired) || (rule.whole && self.fives_reading) {
            return None;
        }
        let places = places_of(rule, base, &self.tree.fives)?;
        let kept = places
            .into_iter()
            .map(|at| stretch_of(base.keys[at].clone()));
        Some(kept.filter(|of| !rule.off.contains(&of.at)).collect())
    }
}

/// A row of the list as a set keeps it.
pub(super) fn stretch_of(key: TapeKey) -> Stretch {
    Stretch {
        at: SetMarket {
            exchange: key.exchange_key.to_string(),
            market: key.market.to_string(),
        },
        from_ms: key.from_ms,
        to_ms: key.to_ms,
    }
}

impl AnalyticsView {
    /// Put a set on the page; its period stays.
    pub(super) fn choose_set(&mut self, chosen: Chosen, cx: &mut Context<Self>) {
        let state = &mut self.ticks[TicksAxis::Backtest];
        state.tapes.choose(chosen);
        // The box of the coin filter is made anew from the filter.
        state.inputs.remove(super::card::COIN_INPUT);
        self.persist_axis_settings(TicksAxis::Backtest, cx);
        self.lay_set(cx);
        let sizes = &self.ticks[TicksAxis::Backtest].tapes.sets.sizes;
        if sizes.get(&chosen).is_none_or(|size| size.coins == 0) {
            self.count_sets(cx);
        }
        self.catch_up_with_downloads(cx);
        cx.notify();
    }

    /// Make the page's rows of its list of the period: the list itself, or the stretches of the
    /// chosen collection.
    pub(super) fn lay_set(&mut self, cx: &mut Context<Self>) {
        let coin_of = self.coin_namer(cx);
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        tapes.sets.retire_cut();
        tapes.sets.unlaid = None;
        if tapes.base_behind {
            // The reading under way lays it when it is over.
            return;
        }
        let Some((base, marked)) = tapes.base.clone() else {
            return;
        };
        let Some(id) = tapes.collection() else {
            self.publish_list(base, marked, cx);
            return;
        };
        tapes.listed.begin();
        let seq = tapes.sets.cut_seq;
        let period = self.tapes_period();
        self.spawn_latest_db(
            &[ReadLane::TapesCut],
            false,
            cx,
            move || {
                let of = store::stretches_of(id, period)?;
                let (tapes, cut) = cut_of(&of, &base.list.tapes, coin_of);
                anyhow::Ok(Arc::new(base.part(tapes, cut)))
            },
            move |this, listed, cx| {
                let tapes = &mut this.ticks[TicksAxis::Backtest].tapes;
                if tapes.sets.cut_seq != seq {
                    return;
                }
                match listed {
                    Ok(listed) => this.publish_list(listed, marked, cx),
                    Err(cause) => {
                        log::warn!("[x] tapes: a set cannot be read: {cause:#}");
                        tapes.listed = LoadState::Ready(Arc::default());
                        tapes.marked = marked;
                        tapes.count_owed = None;
                        tapes.sets.unlaid = Some(super::sets_panel::failed(&cause));
                        tapes.touch();
                        cx.notify();
                    }
                }
            },
        );
        cx.notify();
    }

    /// Put rows on the page.
    fn publish_list(&mut self, listed: Arc<Listed>, marked: bool, cx: &mut Context<Self>) {
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        tapes.listed = LoadState::Ready(listed);
        tapes.marked = marked;
        tapes.touch();
        tapes.drop_gone_picks();
        self.repick_tape(cx);
        self.start_owed_count(cx);
        cx.notify();
    }

    /// The page's period, its first moment and the first after it, Unix ms.
    pub(super) fn tapes_period(&self) -> (i64, i64) {
        let q = self.tuner_query_all();
        (q.from.max(0) * 1000, q.to.saturating_mul(1000))
    }

    /// Read the sets and count what each holds of the page's period.
    pub(super) fn count_sets(&mut self, cx: &mut Context<Self>) {
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        let Some((base, _)) = tapes.base.clone() else {
            return;
        };
        tapes.sets.count_seq = tapes.sets.count_seq.wrapping_add(1);
        let (seq, chosen) = (tapes.sets.count_seq, tapes.sets.chosen);
        let census = Census {
            base,
            fives: tapes.tree.fives.clone(),
            chosen,
            with_fives: self.is_managing(),
            period: self.tapes_period(),
            q: self.tuner_query_all(),
            coin_of: self.coin_namer(cx),
            place: self.place_of_trades(cx),
        };
        self.spawn_latest_db(
            &[ReadLane::TapesSets],
            false,
            cx,
            move || (census.count(), interrupted()),
            move |this, (counted, cut), cx| {
                let sets = &mut this.ticks[TicksAxis::Backtest].tapes.sets;
                if sets.count_seq != seq || cut {
                    return;
                }
                sets.take(counted);
                cx.notify();
            },
        );
    }

    /// Change the sets' database, then the page by what came of it. The counts follow.
    pub(super) fn write_sets<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        write: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        self.ticks[TicksAxis::Backtest].tapes.sets.said = None;
        cx.spawn(async move |this, cx| {
            let written = cx.background_spawn(async move { write() }).await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    match written {
                        Ok(value) => {
                            this.ticks[TicksAxis::Backtest].tapes.sets.deleted = None;
                            then(this, value, cx);
                        }
                        Err(cause) => {
                            log::warn!("[x] tapes: the sets were not saved: {cause:#}");
                            let sets = &mut this.ticks[TicksAxis::Backtest].tapes.sets;
                            sets.said = Some((super::sets_panel::failed(&cause), true));
                            this.sets_not_written();
                        }
                    }
                    this.count_sets(cx);
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// Save the page's condition as a set.
    pub(super) fn save_rule(&mut self, cx: &mut Context<Self>) {
        let rule = self.ticks[TicksAxis::Backtest].tapes.rule();
        let name = self.rule_name(&rule, cx);
        let head = (name.clone(), rule.clone());
        self.write_sets(
            cx,
            move || store::add_rule(&name, &rule),
            move |this, id, cx| {
                let (name, rule) = head;
                let tapes = &mut this.ticks[TicksAxis::Backtest].tapes;
                // The page is of this very condition already, but for the exchanges the set names;
                // single tapes stay unchecked, which a condition does not keep.
                let picked = rule.exchanges.iter().map(|of| of.as_str().into()).collect();
                tapes.set_filter(|filter| filter.of_set = Some(picked));
                let was = tapes.collection().is_some();
                let rule = Some(rule);
                tapes.sets.heads.push(SetHead { id, name, rule });
                tapes.sets.naming = Some(Naming::of(id));
                tapes.sets.chosen = Chosen::Set(id);
                if was {
                    this.lay_set(cx);
                }
            },
        );
    }

    /// Put the page's condition into the chosen rule.
    pub(super) fn update_rule(&mut self, cx: &mut Context<Self>) {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        let (Some(head), rule) = (tapes.set(), tapes.rule()) else {
            return;
        };
        let (id, taken) = (head.id, rule.clone());
        self.write_sets(
            cx,
            move || store::change_rule(id, &rule),
            move |this, (), _| {
                let sets = &mut this.ticks[TicksAxis::Backtest].tapes.sets;
                if let Some(head) = sets.heads.iter_mut().find(|head| head.id == id) {
                    head.rule = Some(taken);
                }
            },
        );
    }

    /// Save the stretches the user means as a collection. With a collection chosen it is asked
    /// whether they go into that one.
    pub(super) fn save_collection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let of = self.ticks[TicksAxis::Backtest].tapes.meant_stretches();
        self.keep_stretches(of, window, cx);
    }

    /// Put stretches into a collection: into the chosen one if the user says so, else into a new one.
    pub(super) fn keep_stretches(
        &mut self,
        of: Vec<Stretch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tapes = &self.ticks[TicksAxis::Backtest].tapes;
        if of.is_empty() {
            return;
        }
        let Some(head) = tapes.set().filter(|head| head.rule.is_none()) else {
            self.new_collection(of, cx);
            return;
        };
        let (id, view) = (head.id, cx.entity());
        super::sets_panel::ask_into(
            head.name.clone(),
            move |into, _, app| {
                view.update(app, |this, cx| {
                    if into {
                        this.add_to_collection(id, of, cx);
                    } else {
                        this.new_collection(of, cx);
                    }
                });
            },
            window,
            cx,
        );
    }

    /// Make a new collection of stretches and put it on the page.
    pub(super) fn new_collection(&mut self, of: Vec<Stretch>, cx: &mut Context<Self>) {
        let name = super::sets_panel::collection_name();
        let named = name.clone();
        self.write_sets(
            cx,
            move || store::add_collection(&name, &of),
            move |this, (id, _), cx| {
                let sets = &mut this.ticks[TicksAxis::Backtest].tapes.sets;
                sets.heads.push(SetHead {
                    id,
                    name: named,
                    rule: None,
                });
                sets.naming = Some(Naming::of(id));
                this.weigh_sets(cx);
                // Its name is typed on the card.
                this.fold_tapes(false);
                this.choose_set(Chosen::Set(id), cx);
            },
        );
    }

    /// Add stretches to a collection.
    pub(super) fn add_to_collection(&mut self, id: i64, of: Vec<Stretch>, cx: &mut Context<Self>) {
        self.write_sets(
            cx,
            move || {
                store::add(id, &of)?.ok_or_else(|| anyhow::anyhow!("no collection {id} to add to"))
            },
            move |this, added, cx| {
                let sets = &mut this.ticks[TicksAxis::Backtest].tapes.sets;
                sets.said = Some((super::sets_panel::added(added), false));
                this.weigh_sets(cx);
                let sets = &this.ticks[TicksAxis::Backtest].tapes.sets;
                if sets.chosen == Chosen::Set(id) {
                    this.lay_set(cx);
                }
            },
        );
    }

    /// The name typed for a set is taken.
    pub(super) fn name_set(&mut self, id: i64, name: String, cx: &mut Context<Self>) {
        let sets = &mut self.ticks[TicksAxis::Backtest].tapes.sets;
        let Some(head) = sets.heads.iter_mut().find(|head| head.id == id) else {
            return;
        };
        if name.is_empty() || head.name == name {
            return;
        }
        head.name = name.clone();
        self.write_sets(cx, move || store::rename(id, &name), |_, (), _| {});
    }

    /// Delete a set; the page goes to everything when it was the chosen one.
    pub(super) fn delete_set(&mut self, id: i64, cx: &mut Context<Self>) {
        // What it held would go with a cleaning that is under way, and there is no way back from it.
        if self.is_cleaning() {
            return;
        }
        self.write_sets(
            cx,
            move || store::set_deleted(id, true),
            move |this, (), cx| {
                let sets = &mut this.ticks[TicksAxis::Backtest].tapes.sets;
                let Some(at) = sets.heads.iter().position(|head| head.id == id) else {
                    return;
                };
                let chosen = sets.chosen == Chosen::Set(id);
                sets.deleted = Some((sets.heads.remove(at), chosen));
                this.drop_cut_of(id);
                this.tell_downloads(cx);
                this.weigh_sets(cx);
                if chosen {
                    this.choose_set(Chosen::All, cx);
                }
            },
        );
    }

    /// Bring back the set deleted last.
    pub(super) fn restore_set(&mut self, cx: &mut Context<Self>) {
        let sets = &mut self.ticks[TicksAxis::Backtest].tapes.sets;
        let Some((head, chosen)) = sets.deleted.clone() else {
            return;
        };
        let id = head.id;
        self.write_sets(
            cx,
            move || store::set_deleted(id, false),
            move |this, (), cx| {
                let sets = &mut this.ticks[TicksAxis::Backtest].tapes.sets;
                let at = sets.heads.partition_point(|known| known.id < id);
                if sets.heads.get(at).is_some_and(|known| known.id == id) {
                    // Pressed twice before the first was written.
                    return;
                }
                sets.heads.insert(at, head);
                this.tell_downloads(cx);
                this.weigh_sets(cx);
                if chosen {
                    this.choose_set(Chosen::Set(id), cx);
                }
            },
        );
    }

    /// Set the page's period to the days a set is of.
    pub(super) fn show_set_dates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sets = &self.ticks[TicksAxis::Backtest].tapes.sets;
        let Some(Beyond { reach, .. }) = sets.beyond else {
            return;
        };
        // To the minute, which is what the fields show.
        let minute = |ms: i64| ms.div_euclid(60_000) * 60;
        self.set_period(
            Period::Custom(minute(reach.0), minute(reach.1) + 60),
            window,
            cx,
        );
        self.sync_period_pickers(window, cx);
    }
}

#[cfg(test)]
mod tests;
