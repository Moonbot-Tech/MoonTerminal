//! The two reads of the page, which know nothing of each other: the tapes of the period with the
//! trades on them, and the selected strategies with their parameters. Choosing another strategy
//! reads no tape again, and another period no strategy. A third one follows the tapes: which of
//! them have the candles a run looks back on ([`super::fives`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::Context;
use moon_backtest::tuner::tapes::Tested;
use moon_core::db::analytics::Query;
use moon_core::db::tuner::strategy_current_values;
use moon_core::db::tuner::ticks::Deal;
use moon_core::db::tuner::ticks::known_fields::range_spans;
use moon_core::db::tuner::ticks::params;
use moon_core::db::tuner::ticks::tapes::{
    Place, Tape, TapeList, field_names, mark_tapes, read_tapes,
};
use moon_core::db::{FailCode, FailKind, ProfitMetric, ReadFail, current_read_cancellation};
use moon_core::feed::strategy_deps::FieldDeps;
use moon_core::market::trade_replay::trade_cache::cleanings;
use moon_core::session::CoreId;
use moon_core::strat_db::stats::{HeadRow, deleted_heads, live_heads};
use moon_core::symbol::{coin_of_market, strip_contract_suffix};

use super::super::axis::TicksAxis;
use super::super::load::{SelectedValues, now_values, projected_formula_identity, values_of};
use super::super::sections;
use super::super::state::{OwnValues, TicksData};
use super::state::{Listed, Play, settings_sig};
use crate::analytics::AnalyticsView;
use crate::analytics::bg::ReadLane;
use crate::load_state::LoadState;

/// A core that speaks for an exchange: one of those connected there.
#[derive(Clone, Debug)]
pub(super) struct ExchangeCore {
    pub(super) core: CoreId,
    /// BTC's market there.
    pub(super) btc: Option<String>,
}

/// What the list is read under, as one number: the report scope, whose strategies are no part of
/// it since every trade on the tapes is shown, and the exchanges with a connected core, which tell
/// where a trade was made.
fn scope_of(q: &Query, speak: &HashMap<Arc<str>, ExchangeCore>) -> u64 {
    let connected: std::collections::BTreeSet<&Arc<str>> = speak.keys().collect();
    let mut hasher = DefaultHasher::new();
    format!("{q:?}{connected:?}").hash(&mut hasher);
    hasher.finish()
}

/// How often the page reads its list again by itself because tapes of it went.
const CATCH_UP_EVERY: Duration = Duration::from_secs(5 * 60);

/// The tape store did not answer.
fn store_silent() -> ReadFail {
    ReadFail::Failed {
        kind: FailKind::Busy,
        msg: "the tape store did not answer in time".into(),
        path: moon_core::config::paths::trades_db_path()
            .display()
            .to_string()
            .into(),
        operation: "tapes",
        code: FailCode::None,
    }
}

/// Whether the read this is called from was cut: what it brought is no answer.
pub(super) fn interrupted() -> bool {
    current_read_cancellation().is_some_and(|token| token.is_cancelled())
}

/// The records of the selected strategies, each once. A selection that names no core stands for
/// the strategy on every one of `cores`.
fn heads_of(targets: &[(i64, Option<u64>)], cores: &[u64]) -> Vec<HeadRow> {
    let named = targets.iter().filter_map(|&(_, core)| core);
    let asked: HashSet<u64> = if targets.iter().any(|(_, core)| core.is_none()) {
        cores.iter().copied().chain(named).collect()
    } else {
        named.collect()
    };
    let live = asked.into_iter().flat_map(live_heads).map(|(head, _)| head);
    let known: BTreeMap<(i64, u64), HeadRow> = (deleted_heads().into_iter().chain(live))
        .map(|head| ((head.strategy_id, head.core_uid), head))
        .collect();
    let mut seen = HashSet::new();
    (targets.iter())
        .flat_map(|&(sid, core)| {
            (known.range((sid, 0)..=(sid, u64::MAX)))
                .filter(move |((_, of), _)| core.is_none_or(|core| core == *of))
                .map(|(_, head)| head.clone())
        })
        .filter(|head| seen.insert((head.strategy_id, head.core_uid)))
        .collect()
}

/// The selected strategies as read off the UI thread.
struct ScopeRead {
    heads: Vec<HeadRow>,
    fields: Arc<[String]>,
    own: OwnValues,
    now: HashMap<String, super::super::state::NowValue>,
    selected: Vec<SelectedValues>,
    spans: HashMap<&'static str, params::range::FieldSpan>,
}

impl AnalyticsView {
    /// The connected core that speaks for each exchange, the first one in the list of servers.
    pub(super) fn exchange_cores(&self, cx: &Context<Self>) -> HashMap<Arc<str>, ExchangeCore> {
        let backend = self.backend.read(cx);
        let source = backend.session.market_source();
        let mut out: HashMap<Arc<str>, ExchangeCore> = HashMap::new();
        for server in &backend.config.servers {
            let Ok(address) = source.replay_address(server.id) else {
                continue;
            };
            out.entry(address.exchange_key.into())
                .or_insert_with(|| ExchangeCore {
                    core: server.id,
                    btc: source.resolve_market(server.id, &server.market, "BTC"),
                });
        }
        out
    }

    /// Names a market's coin as its core's catalogue does, or by the market's own name where no core
    /// speaks for the exchange. For a read off the UI thread.
    pub(super) fn coin_namer(
        &self,
        cx: &Context<Self>,
    ) -> impl Fn(&str, &str) -> String + Send + 'static + use<> {
        let speak = self.exchange_cores(cx);
        let source = self.backend.read(cx).session.market_source();
        move |exchange, market| {
            let label = (speak.get(exchange)).map(|at| source.market_label(at.core, market));
            let named = label.map(|label| label.display_coin().to_string());
            match named.filter(|coin| !coin.is_empty()) {
                Some(coin) => coin,
                None => strip_contract_suffix(coin_of_market(market)).to_string(),
            }
        }
    }

    /// Tells where a trade of the report was made. For a read off the UI thread.
    pub(super) fn place_of_trades(
        &self,
        cx: &mut Context<Self>,
    ) -> impl FnMut(&Deal) -> Option<Place> + Send + 'static + use<> {
        let mut resolver = self.address_resolver(cx);
        move |deal| {
            let address = resolver.address(deal)?;
            Some(Place {
                exchange_key: address.exchange_key.clone(),
                market: Some(address.market.clone()),
            })
        }
    }

    /// Take the cores the window is filtered to: while no strategy is selected the list is of their
    /// exchanges.
    fn take_core_pick(&mut self, cx: &mut Context<Self>) {
        // A window of every core may still name them one by one, to leave the hidden ones out.
        let cores = if self.core_filter_pinned() || !self.sel_cores.is_empty() {
            self.cores_selected()
        } else {
            Vec::new()
        };
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        tapes.scope.clear();
        tapes.unnamed = cores;
        tapes.touch();
        self.name_core_exchanges(cx);
    }

    /// Take the exchanges of the picked cores that can name them by now. A core names its own once it
    /// is connected, which may be after the page was opened.
    pub(in crate::analytics) fn name_core_exchanges(&mut self, cx: &mut Context<Self>) {
        let tapes = &mut self.ticks[TicksAxis::Backtest].tapes;
        if tapes.unnamed.is_empty() {
            return;
        }
        let source = self.backend.read(cx).session.market_source();
        let of = tapes.unnamed.len();
        tapes.unnamed.retain(|&core| {
            let address = source.replay_address(core);
            let named = address.map(|address| tapes.scope.insert(address.exchange_key.into()));
            named.is_err()
        });
        if tapes.unnamed.len() < of {
            tapes.touch();
            cx.notify();
        }
    }

    /// Read what the scope on screen needs.
    pub(in crate::analytics::tuner) fn reload_tapes(&mut self, cx: &mut Context<Self>) {
        self.reload_tapes_scope(cx);
        self.reload_tapes_list(false, cx);
    }

    /// The report moved. The tapes on screen stay as they are read — a fleet files a new one every
    /// minute, and figures gone pale for each would never be of what is on screen — and the page
    /// says it has something newer ([`Self::refresh_tapes`]). What is still owed is read, and the
    /// strategies when one was written since: "now" is what they hold now.
    pub(in crate::analytics::tuner) fn reload_tapes_after_report(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let state = &self.ticks[TicksAxis::Backtest];
        let schema = sections::schema_signature(self.backend.read(cx).session.store());
        let written = state.tapes.strategies_gen != moon_core::strat_db::generation();
        if !state.needs_reload() && state.keys_sig == Some(schema) && !written {
            return;
        }
        self.reload_tapes(cx);
    }

    /// Read the tapes and the strategies again: the user's own press.
    pub(super) fn refresh_tapes(&mut self, cx: &mut Context<Self>) {
        self.reload_tapes_scope(cx);
        self.reload_tapes_list(true, cx);
    }

    /// A read was cut before its end, by leaving the page or by a move of the report's axis, and
    /// brought nothing to keep. It is made again now, or when the page is next on screen.
    fn tapes_read_cut(&mut self, cx: &mut Context<Self>) {
        if self.axis_on_screen(TicksAxis::Backtest) {
            self.reload_tapes(cx);
        } else {
            let state = &mut self.ticks[TicksAxis::Backtest];
            state.dirty = true;
            // A page come back to counts nothing by itself.
            state.tapes.count_owed = None;
        }
    }

    /// Read the list again when the store let tapes of it go under the page, in the cleaning at start
    /// above all: they can be neither played nor drawn. A store at its limit does so for days on
    /// end, so not more often than [`CATCH_UP_EVERY`]; a count looks for itself.
    pub(in crate::analytics) fn catch_up_with_cleaning(&mut self, cx: &mut Context<Self>) {
        self.look_at_rewrite(cx);
        let on_screen = self.axis_on_screen(TicksAxis::Backtest);
        let state = &mut self.ticks[TicksAxis::Backtest];
        let lately = |at: Instant| at.elapsed() < CATCH_UP_EVERY;
        if !on_screen
            || state.tapes.caught_up.is_some_and(lately)
            || state.tapes.is_counting()
            || !state.search_available()
            || !state.tapes.is_behind_store()
        {
            return;
        }
        state.tapes.caught_up = Some(Instant::now());
        state.owe_recount();
        self.reload_tapes_list(true, cx);
    }

    /// List the tapes of the period, then lay the trades on them.
    ///
    /// Args:
    ///     again: Read them although the list on screen is of this very scope.
    pub(super) fn reload_tapes_list(&mut self, again: bool, cx: &mut Context<Self>) {
        self.take_core_pick(cx);
        let q = self.tuner_query_all();
        let speak = self.exchange_cores(cx);
        let scope = scope_of(&q, &speak);
        let state = &mut self.ticks[TicksAxis::Backtest];
        let read = !state.tapes.base_behind
            && !state.tapes.is_behind_store()
            && (state.tapes.base.as_ref()).is_some_and(|(_, marked)| *marked);
        if !again && read && state.tapes.read_under == Some(scope) {
            // What was cut with the scope before this one is asked for again.
            if matches!(state.tapes.listed, LoadState::Loading { .. }) {
                self.lay_set(cx);
            }
            self.read_fives(cx);
            self.count_sets(cx);
            return;
        }
        state.report_behind = false;
        let tapes = &mut state.tapes;
        tapes.listed.begin();
        tapes.base_behind = true;
        tapes.sets.retire_cut();
        tapes.list_seq = tapes.list_seq.wrapping_add(1);
        tapes.read_under = Some(scope);
        tapes.read_after = cleanings();
        tapes.percent = q.metric == ProfitMetric::Percent;
        let seq = tapes.list_seq;
        let period = (q.from.max(0) * 1000, q.to.saturating_mul(1000));
        // A period that runs into the future is as long as what is over of it.
        let now = moon_core::util::now_unix_ms_i64();
        let over = ((q.from >= 0).then_some(period.0), period.1.min(now));
        let coin_of = self.coin_namer(cx);
        self.spawn_latest_db(
            &[ReadLane::Tapes],
            false,
            cx,
            move || {
                let tapes = read_tapes(period, |exchange, market| Some(coin_of(exchange, market)));
                (tapes, interrupted())
            },
            move |this, (tapes, cut), cx| {
                if this.ticks[TicksAxis::Backtest].tapes.list_seq != seq {
                    return;
                }
                if cut {
                    this.ticks[TicksAxis::Backtest].tapes.read_under = None;
                    this.tapes_read_cut(cx);
                    return;
                }
                let Some(tapes) = tapes else {
                    // The tape store did not answer; nothing is known, which is not "no tapes".
                    let state = &mut this.ticks[TicksAxis::Backtest];
                    (state.tapes.base, state.tapes.base_behind) = (None, false);
                    state.tapes.listed.apply(Err(store_silent()));
                    state.tapes.read_under = None;
                    state.tapes.count_owed = None;
                    state.tapes.touch();
                    cx.notify();
                    return;
                };
                let bare = Listed::new(TapeList::unmarked(tapes.clone())).over(over);
                let state = &mut this.ticks[TicksAxis::Backtest].tapes;
                // Rows that have their badges are not taken off them for the while of a reading.
                let known = (state.base.as_ref()).is_some_and(|(base, _)| base.keys == bare.keys);
                state.base_behind = false;
                if !known {
                    state.base = Some((Arc::new(bare), false));
                    this.lay_set(cx);
                }
                this.read_fives(cx);
                this.mark_tapes(seq, q, tapes, over, cx);
            },
        );
        cx.notify();
    }

    /// Lay the report's trades on the tapes just listed.
    fn mark_tapes(
        &mut self,
        seq: u64,
        q: Query,
        tapes: Vec<Tape>,
        over: (Option<i64>, i64),
        cx: &mut Context<Self>,
    ) {
        let place = self.place_of_trades(cx);
        self.spawn_latest_db(
            &[ReadLane::Tapes],
            false,
            cx,
            move || {
                let listed = |list| Listed::new(list).over(over);
                let marked = mark_tapes(tapes, &q, place).map(listed);
                (marked, interrupted())
            },
            move |this, (marked, cut), cx| {
                let tapes = &mut this.ticks[TicksAxis::Backtest].tapes;
                if tapes.list_seq != seq {
                    return;
                }
                if cut {
                    tapes.read_under = None;
                    this.tapes_read_cut(cx);
                    return;
                }
                match marked {
                    Ok(listed) => {
                        tapes.base = Some((Arc::new(listed), true));
                        tapes.unmarked = None;
                    }
                    // The rows stand without their badges, and can be run at the usual cost.
                    Err(cause) => {
                        tapes.base = tapes.base.take().map(|(base, _)| (base, true));
                        tapes.unmarked = Some(cause);
                    }
                }
                this.lay_set(cx);
                this.count_sets(cx);
            },
        );
    }

    /// Read the selected strategies: what they are, every value they hold, and the grid over them.
    /// Waits for a search or a count over their old values, whose end asks again.
    fn reload_tapes_scope(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.ticks[TicksAxis::Backtest];
        // What runs now runs over these very strategies: a change of them has stopped it.
        if !state.search_available() || state.tapes.is_counting() {
            state.dirty = true;
            return;
        }
        let targets: Vec<(i64, Option<u64>)> = self.visible_target_keys(self.read_core_ids());
        let defaults = self.filter_defaults(cx);
        let (mut keys, numbers, schema, cores) = {
            let backend = self.backend.read(cx);
            let store = backend.session.store();
            let mut keys: HashSet<String> = params::param_keys().into_iter().collect();
            keys.extend(sections::schema_keys(store));
            let numbers = sections::schema_numbers(store);
            let cores: Vec<u64> = backend
                .config
                .servers
                .iter()
                .map(|server| server.id)
                .collect();
            (keys, numbers, sections::schema_signature(store), cores)
        };
        let state = &mut self.ticks[TicksAxis::Backtest];
        state.reread_pending = false;
        state.dirty = false;
        state.keys_sig = Some(schema);
        state.tapes.strategies_gen = moon_core::strat_db::generation();
        state.data.begin();
        state.kpi.begin();
        state.seq = state.seq.wrapping_add(1);
        let seq = state.seq;
        self.spawn_latest_db(
            &[ReadLane::TapesScope],
            false,
            cx,
            move || {
                let heads = heads_of(&targets, &cores);
                let ids = |head: &HeadRow| (head.strategy_id, head.core_uid);
                let names = field_names(heads.iter().map(ids));
                keys.extend(names.iter().cloned());
                let keys: Vec<String> = keys.into_iter().collect();
                let own: OwnValues = (heads.iter())
                    .map(|head| {
                        let (sid, core) = ids(head);
                        let values = strategy_current_values(sid, Some(core), &keys);
                        ((sid, core), Arc::new(values))
                    })
                    .collect();
                let asked: Vec<_> = own.keys().map(|&(sid, core)| (sid, Some(core))).collect();
                let (now, selected) = now_values(&asked, &keys, &own);
                let deps = FieldDeps::load();
                let kinds = kinds_of(&heads);
                let read = ScopeRead {
                    spans: range_spans(&numbers, &kinds, &values_of(&selected), &defaults, &deps),
                    fields: names.into_iter().collect(),
                    heads,
                    own,
                    now,
                    selected,
                };
                (read, interrupted())
            },
            move |this, (read, cut), cx| {
                if this.ticks[TicksAxis::Backtest].seq != seq {
                    return;
                }
                if cut {
                    this.tapes_read_cut(cx);
                    return;
                }
                this.take_tapes_scope(read, cx);
                cx.notify();
            },
        );
    }

    /// Put the strategies just read on the page.
    fn take_tapes_scope(&mut self, read: ScopeRead, cx: &mut Context<Self>) {
        let ScopeRead {
            heads,
            fields,
            own,
            now,
            selected,
            spans,
        } = read;
        let kinds = kinds_of(&heads);
        let (grid, integers, plays) = {
            let backend = self.backend.read(cx);
            let store = backend.session.store();
            let source = backend.session.market_source();
            let strategies: Vec<_> = own.iter().map(|(&of, values)| (of, &**values)).collect();
            let plays: Arc<[Play]> = (heads.iter())
                .filter_map(|head| {
                    let of = (head.strategy_id, head.core_uid);
                    let tested = Arc::new(Tested {
                        kind: head.kind.clone(),
                        own: Arc::clone(own.get(&of)?),
                    });
                    Some(Play {
                        strategy_id: of.0,
                        core_uid: of.1,
                        kind: head.kind_ordinal,
                        exchange: (source.replay_address(of.1).ok())
                            .map(|address| address.exchange_key.into()),
                        sig: settings_sig(&tested),
                        tested,
                    })
                })
                .collect();
            (
                sections::whole_grid(store, &kinds, &strategies),
                sections::integer_keys(TicksAxis::Backtest, store),
                plays,
            )
        };
        let state = &mut self.ticks[TicksAxis::Backtest];
        state.capture_formula_identity(projected_formula_identity(
            selected.iter().map(|(_, values)| values.as_ref()),
        ));
        let data = TicksData {
            axis: TicksAxis::Backtest,
            kinds,
            now,
            own,
            grid: grid.into(),
            spans: Arc::new(spans),
            integers: Arc::new(integers),
            ..TicksData::default()
        };
        state.publish(Ok(data), false);
        state.mark_rows_judged();
        state.tapes.take_plays(plays, fields);
        self.draw_tape_trades(cx);
        self.start_owed_count(cx);
    }
}

/// The kinds of the strategies, each once.
fn kinds_of(heads: &[HeadRow]) -> Vec<String> {
    let mut kinds: Vec<String> = heads.iter().map(|head| head.kind.clone()).collect();
    kinds.sort();
    kinds.dedup();
    kinds
}
