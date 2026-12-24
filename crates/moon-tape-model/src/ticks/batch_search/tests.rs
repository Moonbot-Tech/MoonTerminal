//! The search over a synthetic engine: what it finds, what it asks for, and what it refuses.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::threshold_search::SearchHandle;
use crate::ticks::fixtures::{deal, tape};
use crate::ticks::params::range::Grids;
use crate::ticks::params::{StrategyValues, entry_params_for, exit_params};
use crate::ticks::search::{RiskLimits, SearchResult, suggest_with_candidate};
use crate::ticks::simulate;

mod noise;
mod parity;
mod several;

type Values = HashMap<String, String>;
type Price<'a> = dyn Fn(&PreparedDeal, &Values) -> ReplayedDeal + Sync + 'a;

/// An engine that answers from a formula, and records what it was asked.
struct Toy<'a> {
    price: &'a Price<'a>,
    /// Every (deal, variant) pair priced.
    seen: Mutex<Vec<(i64, Changes)>>,
    /// Called before each batch with how many came before it.
    before: &'a (dyn Fn(usize) + Sync),
    calls: AtomicUsize,
}

impl<'a> Toy<'a> {
    fn new(price: &'a Price<'a>) -> Self {
        Self {
            price,
            seen: Mutex::default(),
            before: &|_| {},
            calls: AtomicUsize::new(0),
        }
    }

    /// No pair was priced twice.
    fn assert_no_repeats(&self) {
        let seen = self.seen.lock().expect("seen");
        let distinct: HashSet<_> = seen.iter().collect();
        assert_eq!(distinct.len(), seen.len(), "a pair was priced twice");
    }
}

impl BatchScorer for Toy<'_> {
    fn price(
        &self,
        deals: &[PreparedDeal],
        variants: &[Changes],
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<Vec<Vec<Results>>> {
        (self.before)(self.calls.fetch_add(1, Ordering::Relaxed));
        if cancelled() {
            return None;
        }
        let mut seen = self.seen.lock().expect("seen");
        Some(
            deals
                .iter()
                .map(|deal| {
                    variants
                        .iter()
                        .map(|changes| {
                            seen.push((deal.deal.report_uid, changes.clone()));
                            let mut values = (*deal.own).clone();
                            values.extend(changes.iter().cloned());
                            vec![(self.price)(deal, &values)]
                        })
                        .collect()
                })
                .collect(),
        )
    }
}

/// `n` deals an hour apart under one strategy, each a fact of +1.
fn sample(n: i64, own: &[(&str, &str)]) -> Vec<PreparedDeal> {
    let own: Arc<Values> = Arc::new(
        [("UseStopLoss", "YES"), ("StopLoss", "-2")]
            .iter()
            .chain(own)
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
    );
    (1..=n)
        .map(|uid| {
            let mut d = deal();
            d.kind = "Spread".into();
            d.report_uid = uid;
            d.buy_ms = uid * 3_600_000;
            d.close_ms = d.buy_ms + 10_000;
            d.fact_pnl = 1.0;
            PreparedDeal {
                ticks: tape(&[(d.buy_ms, 100.0)]).into(),
                deal: d,
                entry_line: None,
                trail_ms: 1_000,
                own: Arc::clone(&own),
            }
        })
        .collect()
}

fn number(values: &Values, key: &str, default: f64) -> f64 {
    values
        .get(key)
        .map_or(default, |v| v.parse().expect("a number"))
}

/// A closed trade that makes `profit`.
fn made(deal: &PreparedDeal, profit: f64) -> ReplayedDeal {
    ReplayedDeal::closed(profit, 100.0, deal.deal.close_ms)
}

/// What a test varies; the rest is one restart from the strategies, nothing limited.
struct Setup {
    held: Values,
    defaults: HashMap<String, f64>,
    locked: HashSet<String>,
    grids: Grids,
    fields: Vec<&'static TickParam>,
    restarts: usize,
    seed: u64,
    min_n: Option<i64>,
    risk: RiskLimits,
    nest: bool,
    screen: bool,
    train_frac: f64,
}

impl Setup {
    /// Exit number fields of the schema, each with its grid.
    fn numbers(fields: &[(&str, &[f64])]) -> Self {
        let mut grids = Grids::default();
        let fields = fields
            .iter()
            .map(|(key, points)| {
                let field = schema_field(key, ParamGroup::Exit, FieldValues::Number);
                grids.insert(field.key, Arc::from(*points));
                field
            })
            .collect();
        Self {
            held: HashMap::new(),
            defaults: HashMap::new(),
            locked: HashSet::new(),
            grids,
            fields,
            restarts: 1,
            seed: 7,
            min_n: Some(1),
            risk: RiskLimits::default(),
            nest: false,
            screen: false,
            train_frac: 0.7,
        }
    }

    fn with<D, R>(
        &self,
        scorer: &dyn BatchScorer<D>,
        run: impl FnOnce(&BatchSearch<'_, D>) -> R,
    ) -> R {
        run(&BatchSearch {
            params: SearchParams {
                held: &self.held,
                defaults: &self.defaults,
                kind: "Spread",
                vary_entry: true,
                vary_exit: true,
                locked: &self.locked,
                grids: &self.grids,
                restarts: self.restarts,
                min_n: self.min_n,
                seed: Some(self.seed),
                train_frac: self.train_frac,
                max_passes: 16,
                model: ModelSettings::default(),
                keep_corridor: true,
                risk: self.risk,
                screen_entry: self.screen,
            },
            fields: &self.fields,
            nest: self.nest,
            scorer,
        })
    }

    fn run<D: SampleItem>(&self, deals: &[D], scorer: &dyn BatchScorer<D>) -> BatchSuggested {
        self.run_under(deals, scorer, &SearchHandle::new())
    }

    fn run_under<D: SampleItem>(
        &self,
        deals: &[D],
        scorer: &dyn BatchScorer<D>,
        handle: &SearchHandle,
    ) -> BatchSuggested {
        self.with(scorer, |search| suggest_batched(deals, search, handle))
    }
}

/// `0, 1, … n`.
fn steps(n: usize) -> Vec<f64> {
    (0..=n).map(|i| i as f64).collect()
}

fn answer(got: &BatchSuggested) -> &SearchResult {
    got.suggested.result.as_ref().expect("an answer")
}

fn values(got: &BatchSuggested) -> BTreeMap<String, String> {
    answer(got).values.iter().cloned().collect()
}

fn pairs(want: &[(&str, &str)]) -> BTreeMap<String, String> {
    want.iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

/// A bowl over four fields the model has no name for, one of them a switch and one a choice.
fn bowl(deal: &PreparedDeal, v: &Values) -> ReplayedDeal {
    let far = (number(v, "ToyA", 3.0) - 12.0).powi(2) + (number(v, "ToyB", 3.0) - 5.0).powi(2);
    let on = v.get("ToySwitch").is_some_and(|v| v == "YES");
    let mode = v.get("ToyMode").is_some_and(|v| v == "Late");
    made(
        deal,
        100.0 - far + if on { 7.0 } else { 0.0 } + if mode { 3.0 } else { 0.0 },
    )
}

fn bowl_setup() -> Setup {
    let grid = steps(20);
    let mut setup = Setup::numbers(&[("ToyA", &grid), ("ToyB", &grid)]);
    setup.fields.push(schema_field(
        "ToySwitch",
        ParamGroup::Entry,
        FieldValues::Switch,
    ));
    let modes = ["Early", "Late", "Never"].map(String::from);
    setup.fields.push(schema_field(
        "ToyMode",
        ParamGroup::Entry,
        FieldValues::Choice(&modes),
    ));
    setup
}

/// The optimum of fields the model does not know is found, and the result carries it as the
/// model's search does.
#[test]
fn a_known_optimum_over_any_field_is_found() {
    let deals = sample(40, &[("ToyA", "3"), ("ToyB", "3")]);
    let toy = Toy::new(&bowl);
    let got = bowl_setup().run(&deals, &toy);
    assert_eq!(
        values(&got),
        pairs(&[
            ("ToyA", "12"),
            ("ToyB", "5"),
            ("ToyMode", "Late"),
            ("ToySwitch", "YES")
        ])
    );
    let found = answer(&got);
    assert_eq!((found.train.n, found.train.profit), (28, 28.0 * 110.0));
    let base = found.base_train.as_ref().expect("the base closes all");
    assert_eq!(base.profit, 28.0 * (100.0 - 81.0 - 4.0));
    assert_eq!(found.holdout.as_ref().map(|h| h.n), Some(12));
    assert!(found.base_known() && !found.holdout_loses);
    assert_eq!(
        found.searched,
        ["ToyA", "ToyB", "ToyMode", "ToySwitch"].map(String::from)
    );
}

/// The walk asks for the same points as one by one — `stats.evaluations` is its own count — but
/// the engine is called a fraction as often, and never twice for one pair.
#[test]
fn points_are_priced_in_batches_and_never_twice() {
    let deals = sample(40, &[("ToyA", "3"), ("ToyB", "3")]);
    let toy = Toy::new(&bowl);
    let mut setup = bowl_setup();
    setup.restarts = 8;
    let got = setup.run(&deals, &toy);
    let asked = answer(&got).stats.evaluations;
    let work = got.work;
    eprintln!("point by point: {asked} requests; batched: {work:?}");
    toy.assert_no_repeats();
    assert_eq!(toy.calls.load(Ordering::Relaxed), work.batches);
    assert_eq!(toy.seen.lock().expect("seen").len(), work.evaluations);
    assert!(work.variants < asked, "{work:?} against {asked}");
    assert!(
        work.batches * 8 < asked,
        "one call per point came back: {work:?} against {asked}"
    );
}

/// With one restart and nothing to move, a pass over four fields is one or two batches, not one
/// per field.
#[test]
fn fields_fill_a_batch_side_by_side() {
    let deals = sample(40, &[("ToyA", "12"), ("ToyB", "5")]);
    let toy = Toy::new(
        &|deal, v| match number(v, "ToyA", 12.0) + number(v, "ToyB", 5.0) {
            17.0 if !v.contains_key("ToySwitch") && !v.contains_key("ToyMode") => made(deal, 5.0),
            _ => made(deal, 1.0),
        },
    );
    let got = bowl_setup().run(&deals, &toy);
    assert!(answer(&got).values.is_empty());
    // The base over the sample, then 20 + 20 + 2 + 3 values together.
    assert_eq!(got.work.batches, 2, "{:?}", got.work);
}

/// One seed, one answer and one run, whatever else is random; another seed walks elsewhere.
#[test]
fn a_seed_repeats_the_run() {
    let deals = sample(40, &[("ToyA", "3"), ("ToyB", "3")]);
    let mut setup = bowl_setup();
    setup.restarts = 5;
    let run = |setup: &Setup| {
        let toy = Toy::new(&bowl);
        let got = setup.run(&deals, &toy);
        (
            format!("{:?} {:?} {:?}", got.suggested, got.checks, got.work),
            toy.seen.into_inner().expect("seen"),
        )
    };
    let first = run(&setup);
    assert!(first == run(&setup), "one seed gave two runs");
    setup.seed = 8;
    assert!(first.1 != run(&setup).1, "the seed plays no part");
}

/// A field in effect on no strategy, and a value every strategy holds already, are never sent.
#[test]
fn what_moves_nothing_is_not_priced() {
    let mut setup = Setup::numbers(&[
        ("SecondStopLoss", &[-3.0, -2.0, -1.0]),
        ("ToyA", &[1.0, 2.0]),
        ("ToyC", &[0.0, 4.0]),
        ("BV_SV_Ratio", &[1.0, 2.0]),
    ]);
    setup.defaults = [
        ("toyc".to_string(), 4.0),
        ("usebv_sv_stop".to_string(), 0.0),
    ]
    .into();
    setup.restarts = 4;
    // `UseSecondStop` is off, so its level is out of effect, and so is a ratio whose switch the
    // strategy leaves at the schema's off; "1.0" and "1" are one value; the strategy leaves ToyC
    // out, which is the schema's 4.
    let deals = sample(
        30,
        &[
            ("ToyA", "1.0"),
            ("UseSecondStop", "NO"),
            ("SecondStopLoss", "-3"),
        ],
    );
    let toy = Toy::new(&|deal, v| made(deal, number(v, "ToyA", 0.0)));
    setup.run(&deals, &toy);
    let seen = toy.seen.lock().expect("seen");
    for (_, changes) in seen.iter() {
        assert!(
            changes
                .iter()
                .all(|(k, _)| k != "SecondStopLoss" && k != "BV_SV_Ratio")
        );
        assert!(!changes.contains(&("ToyA".into(), "1".into())));
        assert!(!changes.contains(&("ToyC".into(), "4".into())));
    }
}

/// A switch the search turns on brings the locked number behind it into the answer.
#[test]
fn a_switch_turned_on_brings_its_number() {
    let mut setup = Setup::numbers(&[("SecondStopLoss", &[-3.0, -2.0, -1.0])]);
    setup.fields.push(schema_field(
        "UseSecondStop",
        ParamGroup::Exit,
        FieldValues::Switch,
    ));
    setup.locked.insert("SecondStopLoss".into());
    setup.defaults = [("secondstoploss".to_string(), -2.0)].into();
    let deals = sample(30, &[]);
    let toy = Toy::new(&|deal, v| {
        let on = v.get("UseSecondStop").is_some_and(|v| v == "YES");
        made(deal, if on { 5.0 } else { 1.0 })
    });
    let got = setup.run(&deals, &toy);
    assert_eq!(
        values(&got),
        pairs(&[("SecondStopLoss", "-2"), ("UseSecondStop", "YES")])
    );
}

/// The held edits lie under every variant but the strategies as they stand, and a searched
/// field's held value is set aside.
#[test]
fn held_edits_lie_under_every_variant() {
    let mut setup = Setup::numbers(&[("ToyA", &[1.0, 2.0, 3.0])]);
    setup.held = [("ToyB", "9"), ("ToyA", "2")]
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .into();
    let deals = sample(30, &[("ToyA", "1"), ("ToyB", "0")]);
    let toy = Toy::new(&|deal, v| made(deal, number(v, "ToyA", 0.0) + number(v, "ToyB", 0.0)));
    let got = setup.run(&deals, &toy);
    assert_eq!(values(&got), pairs(&[("ToyA", "3")]));
    let found = answer(&got);
    assert_eq!(found.train.avg(), 12.0);
    assert_eq!(found.base_train.as_ref().map(|b| b.avg()), Some(1.0));
    let seen = toy.seen.lock().expect("seen");
    assert!(
        seen.iter()
            .all(|(_, c)| c.is_empty() || c.contains(&("ToyB".into(), "9".into())))
    );
}

/// A kept Stop answers with the best point met, finished on the holdout; a cancel answers nothing
/// and asks the engine nothing more.
#[test]
fn stop_keeps_the_best_and_cancel_drops_it() {
    let deals = sample(40, &[("ToyA", "3"), ("ToyB", "3")]);
    let mut setup = bowl_setup();
    setup.restarts = 50;
    let handle = SearchHandle::new();
    let mut toy = Toy::new(&bowl);
    let finish = |calls: usize| {
        if calls == 3 {
            handle.finish();
        }
    };
    toy.before = &finish;
    let got = setup.run_under(&deals, &toy, &handle);
    let found = answer(&got);
    assert!(found.stats.stopped && found.stats.restarts < 50);
    assert!(found.train.profit > found.base_train.as_ref().expect("base").profit);
    assert!(found.holdout.as_ref().is_some_and(|h| h.n == 12));
    assert!(got.checks.is_some());

    let handle = SearchHandle::new();
    let mut toy = Toy::new(&bowl);
    let cancel = |calls: usize| {
        if calls == 3 {
            handle.cancel();
        }
    };
    toy.before = &cancel;
    let got = setup.run_under(&deals, &toy, &handle);
    assert_eq!(
        got.suggested.result.as_ref().err(),
        Some(&SearchMiss::Nothing)
    );
    assert!(got.checks.is_none() && got.suggested.candidate.is_none());
    assert_eq!(toy.calls.load(Ordering::Relaxed), 4);
}

/// A cancel that comes only while the answer is being finished still drops it.
#[test]
fn a_cancel_after_the_walks_drops_the_answer() {
    let deals = sample(40, &[("ToyA", "3")]);
    let setup = Setup::numbers(&[("ToyA", &[3.0, 12.0])]);
    let handle = SearchHandle::new();
    let price = |deal: &PreparedDeal, v: &Values| {
        // The first pair of a changed variant on a held-back deal: the walks are over.
        if deal.deal.report_uid > 28 && v["ToyA"] == "12" {
            handle.cancel();
        }
        bowl(deal, v)
    };
    let got = setup.run_under(&deals, &Toy::new(&price), &handle);
    assert_eq!(
        got.suggested.result.as_ref().err(),
        Some(&SearchMiss::Nothing)
    );
    assert!(got.checks.is_none());
}

/// The trade floor, the risk limits against the fact, an open deal and a missing guard each
/// refuse the point that pays most.
#[test]
fn the_refusals_of_the_model_search_hold() {
    let deals = sample(40, &[("ToyA", "0")]);
    let base = || Setup::numbers(&[("ToyA", &[0.0, 1.0, 2.0])]);
    // 2 pays most but trades few; 1 pays a little and trades all.
    let few = |deal: &PreparedDeal, v: &Values| match number(v, "ToyA", 0.0) as i64 {
        2 if deal.deal.report_uid > 5 => ReplayedDeal::not_entered(),
        2 => made(deal, 1_000.0),
        1 => made(deal, 2.0),
        _ => made(deal, 1.0),
    };
    let mut setup = base();
    assert_eq!(
        values(&setup.run(&deals, &Toy::new(&few))),
        pairs(&[("ToyA", "2")])
    );
    setup.min_n = Some(20);
    assert_eq!(
        values(&setup.run(&deals, &Toy::new(&few))),
        pairs(&[("ToyA", "1")])
    );
    // 2 pays most through a deep fall; the fact never fell.
    let deep = |deal: &PreparedDeal, v: &Values| match number(v, "ToyA", 0.0) as i64 {
        2 if deal.deal.report_uid == 3 => made(deal, -500.0),
        2 => made(deal, 1_000.0),
        1 => made(deal, 2.0),
        _ => made(deal, 1.0),
    };
    let mut setup = base();
    setup.risk.drawdown_pct = Some(20.0);
    assert_eq!(
        values(&setup.run(&deals, &Toy::new(&deep))),
        pairs(&[("ToyA", "1")])
    );
    // 2 pays most and leaves one deal open.
    let open = |deal: &PreparedDeal, v: &Values| match number(v, "ToyA", 0.0) as i64 {
        2 if deal.deal.report_uid == 3 => ReplayedDeal::open(Some(-900.0)),
        2 => made(deal, 1_000.0),
        1 => made(deal, 2.0),
        _ => made(deal, 1.0),
    };
    let got = base().run(&deals, &Toy::new(&open));
    assert_eq!(values(&got), pairs(&[("ToyA", "1")]));
    // The same as an entry field: it steers by the open point and hands it back beside.
    let mut setup = base();
    setup.fields = vec![schema_field("ToyA", ParamGroup::Entry, FieldValues::Number)];
    let got = setup.run(&deals, &Toy::new(&open));
    assert_eq!(values(&got), pairs(&[("ToyA", "1")]));
    let beside = got.suggested.candidate.as_ref().expect("a candidate");
    assert_eq!((beside.open, beside.values.len()), (1, 1));
    // Without a stop nothing guards a trade, however well it pays.
    let mut setup = base();
    setup.fields.push(schema_field(
        "UseStopLoss",
        ParamGroup::Exit,
        FieldValues::Switch,
    ));
    let toy = Toy::new(&|deal, v| made(deal, if v["UseStopLoss"] == "NO" { 50.0 } else { 1.0 }));
    assert!(values(&setup.run(&deals, &toy)).is_empty());
    assert!(
        toy.seen
            .lock()
            .expect("seen")
            .iter()
            .all(|(_, c)| c.iter().all(|(k, _)| k != "UseStopLoss")),
        "an unguarded point was priced"
    );
}

/// A deal the engine cannot answer at the base leaves the sample; one it cannot answer under a
/// point refuses the point, as does a result that is no number and a pair left out of the reply.
#[test]
fn a_deal_without_an_answer_refuses_the_point() {
    let deals = sample(40, &[("ToyA", "0")]);
    let setup = Setup::numbers(&[("ToyA", &[0.0, 1.0, 2.0])]);
    let toy = Toy::new(&|deal, v| match number(v, "ToyA", 0.0) as i64 {
        _ if deal.deal.report_uid == 1 => ReplayedDeal::failed(),
        2 if deal.deal.report_uid == 9 => made(deal, f64::NAN),
        2 => made(deal, 1_000.0),
        n => made(deal, 1.0 + n as f64),
    });
    let got = setup.run(&deals, &toy);
    assert_eq!(values(&got), pairs(&[("ToyA", "1")]));
    assert_eq!(got.work.failed_deals, 1);
    let found = answer(&got);
    assert_eq!(
        found.fact_train.n + found.holdout.as_ref().expect("held").n,
        39
    );

    /// Answers the base only.
    struct Short;
    impl BatchScorer for Short {
        fn price(
            &self,
            deals: &[PreparedDeal],
            variants: &[Changes],
            _: &(dyn Fn() -> bool + Sync),
        ) -> Option<Vec<Vec<Results>>> {
            let base = variants.iter().take_while(|c| c.is_empty()).count();
            Some(
                deals
                    .iter()
                    .map(|d| vec![vec![made(d, 1.0)]; base])
                    .collect(),
            )
        }
    }
    assert!(values(&setup.run(&deals, &Short)).is_empty());
}

/// A held-back deal the engine fails on under the answer is one without a result: it speaks
/// against the answer, though the strategies lost on it.
#[test]
fn a_failed_held_back_deal_is_no_gain() {
    let deals = sample(40, &[("ToyA", "0")]);
    let setup = Setup::numbers(&[("ToyA", &[0.0, 1.0, 2.0])]);
    let toy = Toy::new(&|deal, v| {
        let moved = number(v, "ToyA", 0.0) == 1.0;
        match deal.deal.report_uid {
            35 if moved => ReplayedDeal::failed(),
            35 => made(deal, -100.0),
            _ => made(deal, if moved { 2.0 } else { 1.0 }),
        }
    });
    let got = setup.run(&deals, &toy);
    assert_eq!(values(&got), pairs(&[("ToyA", "1")]));
    let found = answer(&got);
    assert_eq!(found.holdout_open, 1);
    assert!(found.holdout_loses && found.holdout_open_profit.is_nan());
    let holdout = got.checks.as_ref().expect("checks").holdout;
    let holdout = holdout.expect("a holdout");
    assert_eq!(holdout.unknown, 1);
    assert!(!holdout.survives());
}

/// An engine that gives a batch up with nobody asking has failed, not stopped: its points are
/// refused and the run says it went to the end.
#[test]
fn an_engine_that_gives_up_refuses_its_points() {
    struct Dies(AtomicUsize);
    impl BatchScorer for Dies {
        fn price(
            &self,
            deals: &[PreparedDeal],
            variants: &[Changes],
            _: &(dyn Fn() -> bool + Sync),
        ) -> Option<Vec<Vec<Results>>> {
            (self.0.fetch_add(1, Ordering::Relaxed) == 0).then(|| {
                deals
                    .iter()
                    .map(|d| vec![vec![made(d, 1.0)]; variants.len()])
                    .collect()
            })
        }
    }
    let deals = sample(40, &[("ToyA", "0")]);
    let setup = Setup::numbers(&[("ToyA", &[0.0, 1.0, 2.0])]);
    let got = setup.run(&deals, &Dies(AtomicUsize::new(0)));
    let found = answer(&got);
    assert!(found.values.is_empty() && !found.stats.stopped);
    assert_eq!(found.stats.unjudged_refused, 2);
}

/// A Stop inside a walk's last step leaves that walk unfinished, not converged.
#[test]
fn a_stop_in_the_last_step_is_said() {
    let deals = sample(40, &[("ToyA", "0")]);
    let setup = Setup::numbers(&[("ToyA", &[0.0, 1.0, 2.0])]);
    let handle = SearchHandle::new();
    let mut toy = Toy::new(&bowl);
    let finish = |calls: usize| {
        if calls == 1 {
            handle.finish();
        }
    };
    toy.before = &finish;
    let got = setup.run_under(&deals, &toy, &handle);
    let found = answer(&got);
    assert!(found.stats.stopped && !found.stats.converged);
    assert_eq!((found.stats.restarts, handle.completed()), (0, 0));
}

/// A threshold searched over a held formula is told from the held one, though it is the
/// strategy's own: the engine is sent it.
#[test]
fn a_threshold_is_compared_with_the_held_formula() {
    let (own, held) = ("EMA(2s,1s) < 1", "EMA(2s,1s) < 3");
    let deals = sample(30, &[("SellByCustomEMA", own)]);
    let mut setup = Setup::numbers(&[("SellByCustomEMA#1", &[1.0, 3.0])]);
    setup.held = [("SellByCustomEMA".to_string(), held.to_string())].into();
    let toy = Toy::new(&|deal, v| {
        let at = v.get("SellByCustomEMA#1").map(String::as_str);
        made(deal, if at == Some("1") { 9.0 } else { 1.0 })
    });
    setup.run(&deals, &toy);
    let slot = ("SellByCustomEMA#1".to_string(), "1".to_string());
    let seen = toy.seen.lock().expect("seen");
    assert!(seen.iter().any(|(_, changes)| changes.contains(&slot)));
}

/// A sample too small is refused before anything but its base is priced.
#[test]
fn a_small_sample_is_refused_before_the_search() {
    let deals = sample(19, &[("ToyA", "3")]);
    let toy = Toy::new(&bowl);
    let got = bowl_setup().run(&deals, &toy);
    assert_eq!(
        got.suggested.result.as_ref().err(),
        Some(&SearchMiss::TooFew { n: 19 })
    );
    assert_eq!(toy.calls.load(Ordering::Relaxed), 1);
}

/// A gain one deal made does not survive without it; one every deal shares does. The values
/// beside the answer come with their results, and a grid's edge has none.
#[test]
fn the_checks_say_what_the_answer_rests_on() {
    let deals = sample(40, &[("ToyA", "0")]);
    let setup = Setup::numbers(&[("ToyA", &[0.0, 1.0, 2.0])]);
    let lucky = Toy::new(&|deal, v| {
        let a = number(v, "ToyA", 0.0);
        let one = if a == 1.0 && deal.deal.report_uid == 4 {
            90.0
        } else {
            0.0
        };
        made(deal, 10.0 - a + one)
    });
    let got = setup.run(&deals, &lucky);
    assert_eq!(values(&got), pairs(&[("ToyA", "1")]));
    let checks = got.checks.as_ref().expect("checks");
    // 28 deals lose 1 each, one of them gains 90 on top.
    assert_eq!((checks.train.total, checks.train.best), (62.0, 89.0));
    assert!(!checks.train.survives() && !checks.whole().survives());
    assert_eq!(
        checks.holdout,
        Some(Gain {
            total: -12.0,
            best: 0.0,
            unknown: 0
        })
    );
    let beside = &checks.neighbours[0];
    assert_eq!((beside.key.as_str(), beside.value.as_str()), ("ToyA", "1"));
    assert!(!beside.at_edge());
    let above = beside.above.as_ref().expect("a step above");
    assert_eq!(
        (above.value.as_str(), above.train.tally.profit),
        ("2", 28.0 * 8.0)
    );
    let held = above.holdout.as_ref().expect("a holdout");
    assert_eq!(held.tally.profit, 12.0 * 8.0);
    lucky.assert_no_repeats();

    let shared = Toy::new(&|deal, v| made(deal, number(v, "ToyA", 0.0)));
    let got = setup.run(&deals, &shared);
    let checks = got.checks.as_ref().expect("checks");
    assert!(checks.train.survives() && checks.whole().survives());
    assert!(checks.neighbours[0].at_edge() && checks.neighbours[0].above.is_none());
}

/// A strategy that spends the modifiers' sum on its buy price keeps the terms in the search,
/// though the model sees nothing to spend them on.
#[test]
fn a_term_spent_on_the_buy_is_searched() {
    let setup = Setup::numbers(&[("Add1minDelta", &[0.0, 0.5, 1.0])]);
    let price = |deal: &PreparedDeal, v: &Values| {
        made(
            deal,
            1.0 + number(v, "BuyModifier", 0.0) * number(v, "Add1minDelta", 0.0),
        )
    };
    let spends = setup.run(&sample(30, &[("BuyModifier", "2")]), &Toy::new(&price));
    assert_eq!(values(&spends), pairs(&[("Add1minDelta", "1")]));
    let silent = Toy::new(&price);
    let got = setup.run(&sample(30, &[]), &silent);
    assert!(values(&got).is_empty());
    assert_eq!(got.work.batches, 1, "an inert term was priced");
}

/// The estimate counts what the run then asks for, within a factor of two of a real walk.
#[test]
fn the_size_is_near_what_a_run_asks() {
    let deals = sample(40, &[("ToyA", "3"), ("ToyB", "3")]);
    let toy = Toy::new(&bowl);
    let mut setup = bowl_setup();
    setup.restarts = 4;
    let size = setup.with(&toy, |search| batch_search_size(search, 28));
    let got = setup.run(&deals, &toy);
    let asked = answer(&got).stats.evaluations as f64;
    assert_eq!((size.size.entry_fields, size.size.exit_fields), (2, 2));
    assert!(
        (0.5..2.0).contains(&(size.size.points / asked)),
        "{size:?} against {asked}"
    );
    assert_eq!(size.evaluations(), size.size.points * 28.0);
}

/// A schema field is one descriptor however often it is asked for, and the axis' own where the
/// model has it.
#[test]
fn a_schema_field_is_one_descriptor() {
    let modes = ["A", "B"].map(String::from);
    let ask = || schema_field("ToyOnce", ParamGroup::Entry, FieldValues::Choice(&modes));
    assert!(std::ptr::eq(ask(), ask()));
    assert_eq!(ask().kind, ParamKind::Enum(&["A", "B"]));
    let other = schema_field(
        "ToyOnce",
        ParamGroup::Entry,
        FieldValues::Choice(&modes[..1]),
    );
    assert_eq!(other.kind, ParamKind::Enum(&["A"]));
    let known = schema_field("StopLoss", ParamGroup::Exit, FieldValues::Number);
    assert_eq!(known.section, ParamSection::Stops);
}
