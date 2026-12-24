//! The tapes of a copied data root: how long the list takes and what is on it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use moon_backtest::library::Installer;
use moon_backtest::tuner::input::tells_ticker;
use moon_backtest::tuner::tapes::{CoreTerms, TapeColumn, TapeKey, Tested};
use moon_backtest::tuner::{
    Backtest, DealRun, History, Inputs, Missing, Profile, TapeBacktest, TapeInputs, TapeRun,
    TapeTask, Trust,
};

use super::search::auto_grids;
use super::{Coverage, Deal, KlineCache, Query, btc_markets, core_venues, paths};
use crate::automation::candles::venue_of_key;
use crate::db::tuner::StrategyValuesReader;
use crate::db::tuner::threshold_search::SearchHandle;
use crate::db::tuner::ticks::TICK_PARAMS;
use crate::db::tuner::ticks::batch_search::{BatchScorer, BatchSearch, Changes, suggest_batched};
use crate::db::tuner::ticks::search::SearchParams;
use crate::db::tuner::ticks::tapes::{
    Place, Tape, TapeFacts, TapeList, Unheld, field_names, mark_tapes, prints_of, read_tapes,
    round_trip_ms, worth_of,
};
use crate::market::trade_replay::venue_caps::TickValue;
use crate::strat_db::stats::live_heads;

/// Point the paths at the copied root and take the report's lease.
fn open_root() -> crate::db::report_recovery::ReportWritePermit {
    let root = std::env::var_os("MOON_TICKS_DATA_DIR").expect("MOON_TICKS_DATA_DIR");
    assert!(paths::set_data_dir_override(PathBuf::from(root)));
    crate::db::report_recovery::prepare().expect("the reports' lease")
}

/// The list of the last `days`, of the exchanges `wanted` takes.
fn list(days: i64, wanted: impl Fn(&str) -> bool, venues: &HashMap<u64, String>) -> TapeList {
    let now = crate::util::now_unix_ms_i64();
    let q = Query {
        metric: crate::db::ProfitMetric::Percent,
        ..Default::default()
    };
    let place = |deal: &Deal| {
        Some(Place {
            exchange_key: venues.get(&deal.core_uid)?.clone(),
            market: None,
        })
    };
    let started = Instant::now();
    let coin_of = |exchange: &str, market: &str| {
        wanted(exchange).then(|| crate::symbol::coin_of_market(market).to_string())
    };
    let tapes = read_tapes((now - days * 86_400_000, now), coin_of).expect("the store");
    eprintln!("{} tapes listed in {:?}", tapes.len(), started.elapsed());
    mark_tapes(tapes, &q, place).expect("the report")
}

/// A copied data root as a page of tapes would read it: one strategy, the tapes of its exchange.
struct Bench {
    list: TapeList,
    klines: KlineCache,
    btc: HashMap<String, String>,
    round_trips: HashMap<u64, f64>,
    venues: HashMap<u64, String>,
    library: moon_backtest::library::Library,
    tapes: HashMap<TapeKey, usize>,
}

impl Bench {
    fn open(days: i64, exchange: &str) -> Self {
        let venues = core_venues();
        let list = list(days, |on| on == exchange, &venues);
        let round_trip = |&core: &u64| Some((core, round_trip_ms(core, &list.deals.deals)?));
        let round_trips = venues.keys().filter_map(round_trip).collect();
        let key = |(at, tape): (usize, &Tape)| (key_of(tape), at);
        let dir = std::env::var_os("MOON_BACKTEST_DIR").expect("MOON_BACKTEST_DIR");
        Self {
            tapes: list.tapes.iter().enumerate().map(key).collect(),
            list,
            klines: KlineCache::open_beside(
                paths::klines_db_path(),
                crate::market::keep::TAPES_HELD,
            )
            .expect("the kline cache"),
            btc: btc_markets(),
            round_trips,
            venues,
            library: Installer::new(dir).open().expect("the library"),
        }
    }

    /// The strategies of a kind still on record, those with most trades on the tapes first, and
    /// how many each made.
    fn strategies(&self, kind: &str) -> Vec<((i64, u64), usize)> {
        let mut made: HashMap<(i64, u64), usize> = HashMap::new();
        let live: HashSet<(i64, u64)> = (self.venues.keys())
            .flat_map(|&core| live_heads(core))
            .map(|(head, _)| (head.strategy_id, head.core_uid))
            .collect();
        for deal in (self.list.tapes.iter()).flat_map(|tape| self.list.deals_on(tape)) {
            let of = (deal.strategy_id, deal.core_uid);
            if deal.kind == kind && live.contains(&of) {
                *made.entry(of).or_default() += 1;
            }
        }
        let mut made: Vec<_> = made.into_iter().collect();
        made.sort_by_key(|&(of, trades)| (std::cmp::Reverse(trades), of));
        made
    }

    /// The strategy as it stands today, over every tape of the list.
    fn tasks(&self, (strategy_id, core_uid): (i64, u64), kind: &str) -> Vec<TapeTask> {
        let now = crate::util::now_unix_ms_i64();
        let reader = StrategyValuesReader::new();
        let keys: Vec<String> = field_names([(strategy_id, core_uid)]).into_iter().collect();
        let own = reader.values_at(strategy_id, Some(core_uid), now, &keys);
        let strategy = Arc::new(Tested {
            kind: kind.into(),
            own: Arc::new(own.expect("the strategy's settings")),
        });
        let venue = venue_of_key(&self.venues[&core_uid]).expect("an exchange");
        let deals = self.list.deals.deals.iter();
        let terms = CoreTerms::of(venue, deals.filter(|deal| deal.core_uid == core_uid));
        let task = |tape: &Tape| TapeTask {
            key: key_of(tape),
            coin: Arc::clone(&tape.coin),
            trade: (tape.from_ms, tape.to_ms),
            strategy: Arc::clone(&strategy),
            terms: terms.on(&tape.coin),
            percent: true,
        };
        let mut tasks: Vec<_> = self.list.tapes.iter().map(task).collect();
        TapeTask::sort(&mut tasks);
        tasks
    }

    /// A tape's run, made as the page would make it.
    fn load(&self, task: &TapeTask, core_uid: u64) -> Result<TapeRun, Missing> {
        let tape = &self.list.tapes[self.tapes[&task.key]];
        let (exchange, market) = (&*tape.exchange_key, &*tape.market);
        let span = (tape.from_ms, tape.to_ms);
        let venue = venue_of_key(exchange);
        let ticker = venue.is_some_and(tells_ticker);
        let worth = worth_of(exchange, market, TickValue::Unknown).map_err(unheld)?;
        let facts = TapeFacts::read(&self.list, tape, core_uid, ticker, worth).map_err(unheld)?;
        TapeRun::new(&TapeInputs {
            kind: &task.strategy.kind,
            coin: &tape.coin,
            venue,
            ticks: &facts.ticks,
            tape: span,
            trade: task.trade,
            leverage: 1.0,
            market_deltas: &facts.market_deltas,
            quotes: facts.quotes.as_deref(),
            round_trip_ms: self.round_trips.get(&core_uid).copied(),
            fee: task.terms.side_fee(),
            history: &History::read(
                &self.klines,
                exchange,
                market,
                self.btc.get(exchange).map(String::as_str),
                span,
            )?,
            profile: &Profile {
                timezone_minutes: facts.timezone_minutes,
                ..Profile::default()
            },
        })
    }
}

/// Why a tape has no prints, as the page tells it. There is no core here to tell a contract's size:
/// only what a tape or its market shows by itself is run.
fn unheld(why: Unheld) -> Missing {
    match why {
        Unheld::Silent => Missing::Candles,
        Unheld::Gone => Missing::WholeTape,
        Unheld::NoContractSize => Missing::ContractSize,
    }
}

fn key_of(tape: &Tape) -> TapeKey {
    TapeKey {
        exchange_key: Arc::clone(&tape.exchange_key),
        market: Arc::clone(&tape.market),
        from_ms: tape.from_ms,
        to_ms: tape.to_ms,
    }
}

#[test]
#[ignore = "needs a copied data root in MOON_TICKS_DATA_DIR"]
fn real_data_tape_list() {
    let _permit = open_root();
    let venues = core_venues();
    let cache = crate::market::trade_replay::trade_cache::handle().expect("the tape store");
    for _ in 0..3 {
        let started = Instant::now();
        let held = cache.coverage().expect("an answer").expect("the bounds");
        let stretches: usize = held.values().map(|held| held.spans().len()).sum();
        eprintln!(
            "{} markets, {stretches} stretches in {:?}",
            held.len(),
            started.elapsed()
        );
    }
    for days in [30, 30, 120] {
        let started = Instant::now();
        let list = list(days, |_| true, &venues);
        let took = started.elapsed();
        let mut minutes: Vec<i64> = list
            .tapes
            .iter()
            .map(|tape| tape.len_ms() / 60_000)
            .collect();
        minutes.sort_unstable();
        let share = |part: usize| 100 * part / list.tapes.len().max(1);
        eprintln!(
            "{days} days: {} tapes, {} deals in {took:?}; minutes median {} longest {}; with a mark {} %, with the exchange's deltas {} %; badges in {:?}",
            list.tapes.len(),
            list.deals.deals.len(),
            minutes[minutes.len() / 2],
            minutes[minutes.len() - 1],
            share(
                list.tapes
                    .iter()
                    .filter(|tape| !tape.marks.is_empty())
                    .count()
            ),
            share(
                (list.tapes.iter())
                    .filter(|tape| !list.market_deltas(tape).is_empty())
                    .count()
            ),
            {
                let started = Instant::now();
                let badges: usize = list.tapes.iter().map(|tape| list.badges(tape).len()).sum();
                (badges, started.elapsed())
            }
        );
    }
}

/// What the environment asks for, or this.
fn asked<T: std::str::FromStr>(name: &str, or: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(or)
}

fn told(name: &str, column: &TapeColumn) {
    let closed = &column.closed;
    let trades = column
        .answers
        .iter()
        .flatten()
        .flat_map(|answer| &answer.trades);
    let unlisted = (column.answers.iter().flatten())
        .filter(|answer| answer.unlisted)
        .count();
    let open: Vec<f64> = (trades.clone().filter(|trade| trade.is_open()))
        .map(|trade| trade.percent)
        .collect();
    eprintln!(
        "{name}: closed {} for {:.2} %, wins {:.1} %, pf {:.2}, avg {:.3}, dd {:.2}; open {} for {:.2} (losing {}); entered on {} tapes, not on {}, unlisted {}, without an answer {}; marked {} for {:.2}, dd {:.2}",
        closed.tally.n,
        closed.tally.profit,
        closed.tally.winrate(),
        closed.tally.profit_factor(),
        closed.tally.avg(),
        closed.tally.max_dd,
        closed.open,
        closed.open_profit,
        open.iter().filter(|percent| **percent < 0.0).count(),
        (column.answers.iter().flatten())
            .filter(|answer| !answer.trades.is_empty())
            .count(),
        closed.untraded - unlisted,
        unlisted,
        closed.unjudged,
        column.marked.n,
        column.marked.profit,
        column.marked.max_dd,
    );
}

/// One strategy over every tape of an exchange: how long, what it made, how often it entered where
/// it never traded, and how many of its real trades the runs repeat.
#[test]
#[ignore = "needs a copied data root in MOON_TICKS_DATA_DIR and MOON_BACKTEST_DIR"]
fn real_data_tapes() {
    let _permit = open_root();
    let exchange: String = asked("MOON_TAPES_EXCHANGE", "4:00000000".into());
    let kind: String = asked("MOON_TAPES_KIND", "MoonShot".into());
    let bench = Bench::open(asked("MOON_TICKS_DAYS", 30), &exchange);
    let strategies = bench.strategies(&kind);
    for &(of, made) in (strategies.iter())
        .skip(asked("MOON_TAPES_SKIP", 0))
        .take(asked("MOON_TAPES_TAKE", 1))
    {
        let tasks = bench.tasks(of, &kind);
        eprintln!(
            "{} tapes; the strategy made {made} trades on them; terms {:?}",
            tasks.len(),
            tasks[0].terms
        );
        let backtest = TapeBacktest::new(bench.library, |task: &TapeTask| bench.load(task, of.1));
        let stop: f64 = (tasks[0].strategy.own.get("StopLoss"))
            .and_then(|stop| stop.parse().ok())
            .unwrap_or(-2.0);
        let half: Changes = vec![("StopLoss".into(), format!("{:.2}", stop / 2.0))];
        let variants = [Vec::new(), half];
        for pass in ["now + V1", "again"] {
            let started = Instant::now();
            let expected = backtest.estimate(tasks.iter().map(|_| &*kind), 2);
            let columns = backtest
                .columns(&tasks, &variants, &|| false)
                .expect("not stopped");
            eprintln!("{pass}: {:?}, expected {expected:?}", started.elapsed());
            if pass != "now + V1" {
                continue;
            }
            told("now", &columns[0]);
            told("half the stop", &columns[1]);
            let mut refused: HashMap<String, usize> = HashMap::new();
            let mut remarks: HashMap<String, usize> = HashMap::new();
            for answer in &columns[0].answers {
                match answer {
                    Err(cause) => *refused.entry(cause.to_string()).or_default() += 1,
                    Ok(answer) => {
                        for remark in &answer.remarks {
                            let text = format!("{remark:?}");
                            // The library names the strategy: the name goes no further.
                            let text = text.rsplit(": ").next().unwrap_or(&text);
                            *remarks.entry(text.into()).or_default() += 1;
                        }
                    }
                }
            }
            eprintln!("refused {refused:?}; remarks {remarks:?}");
            // Where it never traded in life.
            let own = |task: &TapeTask| {
                let tape = &bench.list.tapes[bench.tapes[&task.key]];
                (bench.list.deals_on(tape)).any(|deal| (deal.strategy_id, deal.core_uid) == of)
            };
            let count = |of_own: bool| {
                let answers = tasks.iter().zip(&columns[0].answers);
                let answers = answers.filter(|(task, _)| own(task) == of_own);
                answers.fold((0, 0, 0), |(tapes, entered, trades), (_, answer)| {
                    let made = answer.as_ref().map_or(0, |answer| answer.trades.len());
                    (tapes + 1, entered + usize::from(made > 0), trades + made)
                })
            };
            eprintln!(
                "(tapes, entered, trades) where it traded {:?}, where it never did {:?}",
                count(true),
                count(false)
            );
        }
        let started = Instant::now();
        let priced = backtest
            .price(&tasks, &variants, &|| false)
            .expect("not stopped");
        eprintln!(
            "without events: {:?} for {}",
            started.elapsed(),
            priced.len()
        );
        eprintln!("trust: {:?}", trust(&bench, of));
        in_life(&bench, of, &tasks, &priced_now(&backtest, &tasks));
        lists(&bench, of.1, &tasks);
    }
}

/// How many of the strategy's real trades on the tapes the runs repeat under the day's settings.
fn trust(bench: &Bench, of: (i64, u64)) -> Trust {
    let mut on: HashMap<crate::db::tuner::ticks::DealKey, &Tape> = HashMap::new();
    let mut deals: Vec<Deal> = Vec::new();
    for tape in &bench.list.tapes {
        for deal in bench.list.deals_on(tape) {
            let whole = tape.from_ms <= deal.buy_ms && deal.close_ms <= tape.to_ms;
            if (deal.strategy_id, deal.core_uid) == of && whole {
                on.insert(deal.key(), tape);
                deals.push(Deal {
                    round_trip_ms: bench.round_trips.get(&deal.core_uid).copied(),
                    ..deal.clone()
                });
            }
        }
    }
    let keys: Vec<String> = field_names([of]).into_iter().collect();
    let reader = StrategyValuesReader::new();
    let values: Vec<HashMap<String, String>> = (deals.iter())
        .map(|deal| {
            let read = reader.values_at(deal.strategy_id, Some(deal.core_uid), deal.buy_ms, &keys);
            read.unwrap_or_default()
        })
        .collect();
    let load = |deal: &Deal| {
        let tape = on[&deal.key()];
        let (exchange, market) = (&*tape.exchange_key, &*tape.market);
        let span = (tape.from_ms, tape.to_ms);
        let worth = worth_of(exchange, market, TickValue::Unknown).map_err(unheld)?;
        let ticks = prints_of(tape, worth).map_err(unheld)?;
        let btc = bench.btc.get(exchange).map(String::as_str);
        DealRun::new(&Inputs {
            deal,
            venue: venue_of_key(exchange),
            ticks: &ticks,
            covered: &Coverage::one(span),
            history: &History::read(&bench.klines, exchange, market, btc, span)?,
            profile: &Profile::default(),
        })
    };
    let asked: Vec<_> = deals.iter().zip(&values).collect();
    let backtest = Backtest::new(bench.library, &deals, load);
    backtest.trust(&asked, &SearchHandle::new())
}

/// One start of the search over the same tapes, over the fields "Entry/Exit" searches.
#[test]
#[ignore = "needs a copied data root in MOON_TICKS_DATA_DIR and MOON_BACKTEST_DIR"]
fn real_data_tape_search() {
    let _permit = open_root();
    let exchange: String = asked("MOON_TAPES_EXCHANGE", "4:00000000".into());
    let kind: String = asked("MOON_TAPES_KIND", "MoonShot".into());
    let bench = Bench::open(asked("MOON_TICKS_DAYS", 30), &exchange);
    let strategies = bench.strategies(&kind);
    let (of, made) = strategies[asked("MOON_TAPES_SKIP", 0)];
    let tasks = bench.tasks(of, &kind);
    let defaults = HashMap::new();
    let grids = auto_grids(&kind, &tasks[0].strategy.own, &defaults);
    let only: String = asked("MOON_TAPES_FIELDS", String::new());
    let fields: Vec<_> = (TICK_PARAMS.iter())
        .filter(|field| only.is_empty() || only.split(',').any(|key| key == field.key))
        .collect();
    let backtest = TapeBacktest::new(bench.library, |task: &TapeTask| bench.load(task, of.1));
    let search = BatchSearch {
        params: SearchParams {
            held: &HashMap::new(),
            defaults: &defaults,
            kind: &kind,
            vary_entry: true,
            vary_exit: true,
            locked: &HashSet::new(),
            grids: &grids,
            restarts: asked("MOON_TICKS_SEARCH_RESTARTS", 1),
            min_n: None,
            seed: Some(1),
            train_frac: 0.7,
            max_passes: asked("MOON_TAPES_PASSES", 16),
            model: Default::default(),
            keep_corridor: false,
            risk: Default::default(),
            screen_entry: false,
        },
        fields: &fields,
        nest: false,
        scorer: &backtest,
    };
    let started = Instant::now();
    let found = suggest_batched(&tasks, &search, &SearchHandle::new());
    eprintln!(
        "{} tapes, {made} real trades, {} fields: {:?} in {:?}\n{:#?}\n{:#?}",
        tasks.len(),
        fields.len(),
        found.work,
        started.elapsed(),
        found.suggested.result,
        found
            .checks
            .map(|checks| (checks.train, checks.holdout, checks.neighbours.len()))
    );
}

/// The strategy as it stands over the tapes.
fn priced_now<L>(backtest: &TapeBacktest<L>, tasks: &[TapeTask]) -> TapeColumn
where
    L: Fn(&TapeTask) -> Result<TapeRun, Missing> + Sync,
{
    let columns = backtest.columns(tasks, &[Vec::new()], &|| false);
    columns.expect("not stopped").remove(0)
}

/// Whether the money of a run's trade is the money of the real one: over those that entered
/// within a second of each other and left within two and half a per mille of the price.
fn in_life(bench: &Bench, of: (i64, u64), tasks: &[TapeTask], now: &TapeColumn) {
    let (mut fact, mut trades, mut apart, mut size) = (0.0, 0, Vec::new(), Vec::new());
    for (task, answer) in tasks.iter().zip(&now.answers) {
        let tape = &bench.list.tapes[bench.tapes[&task.key]];
        let own = (bench.list.deals_on(tape))
            .filter(|deal| (deal.strategy_id, deal.core_uid) == of && tape.to_ms >= deal.close_ms);
        for deal in own {
            (fact, trades) = (fact + deal.fact_pnl, trades + 1);
            let Ok(answer) = answer else { continue };
            let same = answer.trades.iter().find(|trade| {
                (trade.entry.t_ms - deal.buy_ms).abs() < 1_000
                    && (trade.exit.t_ms - deal.close_ms).abs() < 2_000
                    && (trade.entry.price / deal.buy_price - 1.0).abs() < 5e-4
                    && (trade.exit.price / deal.sell_price - 1.0).abs() < 5e-4
            });
            if let Some(same) = same {
                apart.push(same.percent - deal.fact_pnl);
                size.push(same.spent / deal.spent);
            }
        }
    }
    let middle = |values: &mut Vec<f64>| {
        values.sort_by(f64::total_cmp);
        let at = |part: usize| values.get(values.len() * part / 10).copied();
        (at(1), at(5), at(9))
    };
    eprintln!(
        "in life {trades} trades for {fact:.2} %; the same trades {}: per cent apart {:?}, spent {:?}",
        apart.len(),
        middle(&mut apart),
        middle(&mut size)
    );
}

/// A coin the lists are read to keep the strategy off is one the library does not trade: each
/// such tape is run all the same, under the name of a coin let in.
fn lists(bench: &Bench, core_uid: u64, tasks: &[TapeTask]) {
    let own = &tasks[0].strategy.own;
    let white = own.get("CoinsWhiteList").cloned().unwrap_or_default();
    let backtest = TapeBacktest::new(bench.library, |task: &TapeTask| bench.load(task, core_uid));
    let let_in = crate::symbol::split_coin_list(&white)
        .next()
        .unwrap_or("NOSUCHCOIN");
    let named: Vec<TapeTask> = (tasks.iter().zip(&priced_now(&backtest, tasks).answers))
        .filter(|(_, answer)| answer.as_ref().is_ok_and(|answer| answer.unlisted))
        .map(|(task, _)| TapeTask {
            coin: let_in.into(),
            ..task.clone()
        })
        .collect();
    let forced = priced_now(&backtest, &named);
    eprintln!(
        "{} tapes the lists keep it off, run all the same: {} trades",
        named.len(),
        forced.marked.n
    );
}

/// What a trade left open at a tape's end is worth: every tape cut in the middle, against the same
/// runs on the whole of it; and which of many variants each way of counting it would choose there.
#[test]
#[ignore = "needs a copied data root in MOON_TICKS_DATA_DIR and MOON_BACKTEST_DIR"]
fn real_data_tape_open_rule() {
    let _permit = open_root();
    let exchange: String = asked("MOON_TAPES_EXCHANGE", "4:00000000".into());
    let kind: String = asked("MOON_TAPES_KIND", "MoonShot".into());
    let bench = Bench::open(asked("MOON_TICKS_DAYS", 30), &exchange);
    let strategies = bench.strategies(&kind);
    for &(of, _) in (strategies.iter())
        .skip(asked("MOON_TAPES_SKIP", 0))
        .take(asked("MOON_TAPES_TAKE", 1))
    {
        let whole = bench.tasks(of, &kind);
        let own = &whole[0].strategy.own;
        let grids = auto_grids(&kind, own, &HashMap::new());
        let mut variants: Vec<Changes> = vec![Vec::new()];
        for field in TICK_PARAMS {
            let points = grids.arity(field);
            let held = own.get(field.key);
            if points < 2 || held.is_none() {
                continue;
            }
            for at in [0, points / 3, 2 * points / 3, points - 1] {
                let value = grids.spell(field, at);
                if held != Some(&value) {
                    variants.push(vec![(field.key.into(), value)]);
                }
            }
        }
        let cut: Vec<TapeTask> = (whole.iter())
            .map(|task| {
                let real = bench.list.tapes[bench.tapes[&task.key]].marks.first();
                let real = real.map(|&at| &bench.list.deals.deals[at]);
                // Where a position is likely open: a little after a real entry.
                let after = real.map_or((task.trade.0 + task.trade.1) / 2, |deal| {
                    deal.buy_ms + (deal.close_ms - deal.buy_ms) / 2
                });
                TapeTask {
                    trade: (task.trade.0, after.clamp(task.trade.0 + 1, task.trade.1)),
                    ..task.clone()
                }
            })
            .collect();
        let backtest = TapeBacktest::new(bench.library, |task: &TapeTask| bench.load(task, of.1));
        let run = |tasks: &[TapeTask]| {
            backtest
                .columns(tasks, &variants, &|| false)
                .expect("not stopped")
        };
        let started = Instant::now();
        let (whole, cut) = (run(&whole), run(&cut));
        eprintln!(
            "{} variants twice in {:?}",
            variants.len(),
            started.elapsed()
        );
        let with_open =
            |columns: &[TapeColumn]| columns.iter().filter(|c| c.closed.open > 0).count();
        eprintln!(
            "a trade left open at some tape's end under {} of the variants on whole tapes, under {} on cut ones",
            with_open(&whole),
            with_open(&cut)
        );
        // Under every variant: the open trades of the cut tapes against what they came to.
        let (mut marked, mut came, mut n, mut better) = (0.0, 0.0, 0, 0);
        let (mut losers, mut losers_came) = (0.0, 0.0);
        for (whole, cut) in whole.iter().zip(&cut) {
            for (whole, cut) in whole.answers.iter().zip(&cut.answers) {
                let (Ok(whole), Ok(cut)) = (whole, cut) else {
                    continue;
                };
                for open in cut.trades.iter().filter(|trade| trade.is_open()) {
                    let same = |trade: &&moon_backtest::tuner::tapes::TapeTrade| {
                        trade.entry == open.entry && !trade.is_open()
                    };
                    let Some(same) = whole.trades.iter().find(same) else {
                        continue;
                    };
                    (marked, came, n) = (marked + open.percent, came + same.percent, n + 1);
                    better += usize::from(same.percent > open.percent);
                    if open.percent < 0.0 {
                        (losers, losers_came) = (losers + open.percent, losers_came + same.percent);
                    }
                }
            }
        }
        eprintln!(
            "{n} trades open at the cut: worth {marked:.1} % there, came to {came:.1} % ({better} better); the losing ones {losers:.1} %, came to {losers_came:.1} %"
        );
        // An exit's own field against the tapes the strategy does not enter as it stands.
        let exit = |at: usize| {
            let field = TICK_PARAMS
                .iter()
                .find(|field| field.key == variants[at][0].0);
            field.is_some_and(|field| field.group == crate::db::tuner::ticks::ParamGroup::Exit)
        };
        let (mut asked_of, mut entered) = (0, 0);
        for at in (1..variants.len()).filter(|&at| exit(at)) {
            for (base, answer) in whole[0].answers.iter().zip(&whole[at].answers) {
                if let (Ok(base), Ok(answer)) = (base, answer) {
                    asked_of += usize::from(base.trades.is_empty());
                    entered += usize::from(base.trades.is_empty() && !answer.trades.is_empty());
                }
            }
        }
        eprintln!(
            "an exit field moved on {asked_of} tapes not entered as it stands: entered {entered}"
        );
        // What each way of counting chooses on the cut tapes, and what the choice makes on whole ones.
        type Way = fn(&TapeColumn) -> f64;
        let ways: [(&str, Way); 3] = [
            ("dropped", |c| c.closed.tally.profit),
            ("marked", |c| c.marked.profit),
            ("refused", |c| {
                if c.closed.open > 0 {
                    f64::NEG_INFINITY
                } else {
                    c.closed.tally.profit
                }
            }),
        ];
        for (name, way) in ways {
            let mut order: Vec<usize> = (0..variants.len()).collect();
            order.sort_by(|&a, &b| way(&cut[b]).total_cmp(&way(&cut[a])));
            let kept = order
                .iter()
                .filter(|&&at| way(&cut[at]).is_finite())
                .count();
            let of_top = |n: usize| {
                let top: Vec<f64> = order[..n]
                    .iter()
                    .map(|&at| whole[at].marked.profit)
                    .collect();
                top.iter().sum::<f64>() / n as f64
            };
            eprintln!(
                "{name}: {kept} variants to choose of; the first makes {:.1} % on whole tapes, the first ten {:.1} %; as it stands {:.1} %; its open {}",
                of_top(1),
                of_top(10),
                whole[0].marked.profit,
                cut[order[0]].closed.open
            );
        }
    }
}
