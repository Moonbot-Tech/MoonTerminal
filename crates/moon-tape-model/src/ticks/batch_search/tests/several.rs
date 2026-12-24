//! A sample whose items may make several trades each, and that nobody traded in life.

use super::*;
use crate::metrics::Tally;
use crate::ticks::search::VariantScore;

/// A stretch of tape of an hour, and the strategy to run on it.
#[derive(Clone)]
struct Stretch {
    at: i64,
    own: Arc<Values>,
}

const HOUR_MS: i64 = 3_600_000;

impl SampleItem for Stretch {
    type Key = i64;

    fn key(&self) -> i64 {
        self.at
    }

    fn own(&self) -> &Arc<Values> {
        &self.own
    }

    fn over_ms(&self) -> i64 {
        (self.at + 1) * HOUR_MS
    }

    fn reads_from(&self) -> i64 {
        self.at * HOUR_MS
    }

    fn reads_to(&self) -> i64 {
        self.over_ms()
    }

    fn id(&self) -> i64 {
        self.at
    }

    fn account(scored: VariantScore, _items: usize) -> Option<Tally> {
        (scored.unjudged == 0).then_some(scored.tally)
    }

    fn least_trades(_items: usize, base: Option<&Tally>) -> i64 {
        base.map_or(1, |base| base.n / 2)
    }
}

/// What the engine makes of a stretch under the value of `ToyA`: the trades by hour of its own.
struct Runs(fn(i64, f64) -> Vec<f64>);

impl BatchScorer<Stretch> for Runs {
    fn price(
        &self,
        items: &[Stretch],
        variants: &[Changes],
        _: &(dyn Fn() -> bool + Sync),
    ) -> Option<Vec<Vec<Results>>> {
        let one = |item: &Stretch, changes: &Changes| {
            let toy = changes.iter().find(|(key, _)| key == "ToyA");
            let toy = toy.map_or(0.0, |(_, value)| value.parse().expect("a number"));
            let made = (self.0)(item.at, toy);
            if made.is_empty() {
                return vec![ReplayedDeal::not_entered()];
            }
            let over = |i: usize| item.reads_from() + i as i64;
            (made.into_iter().enumerate())
                .map(|(i, value)| ReplayedDeal::closed(value, 100.0, over(i)))
                .collect()
        };
        let all = |item| variants.iter().map(|changes| one(item, changes)).collect();
        Some(items.iter().map(all).collect())
    }
}

fn run(runs: Runs) -> BatchSuggested {
    let own = Arc::clone(&sample(1, &[("ToyA", "0")])[0].own);
    let stretch = |at| Stretch {
        at,
        own: Arc::clone(&own),
    };
    let items: Vec<Stretch> = (0..40).map(stretch).collect();
    let setup = Setup {
        min_n: None,
        ..Setup::numbers(&[("ToyA", &[0.0, 1.0, 2.0])])
    };
    setup.run(&items, &runs)
}

/// Every trade of a stretch counts in the answer; a stretch without one is no trade and stays in
/// the sample; there being no fact, the strategies as they stand are what the answer is held to.
#[test]
fn the_trades_of_a_stretch_all_count() {
    // One stretch in four trades, twice; under 1 every trade of it makes more.
    let got = run(Runs(|at, toy| match at % 4 {
        0 => vec![1.0 + toy * (2.0 - toy), -0.5],
        _ => Vec::new(),
    }));
    let found = answer(&got);
    assert_eq!(values(&got), pairs(&[("ToyA", "1")]));
    // 28 stretches of 40 are fitted on: seven trade.
    assert_eq!((found.train.n, found.train.profit), (14, 7.0 * 1.5));
    assert_eq!(
        found.holdout.as_ref().map(|t| (t.n, t.profit)),
        Some((6, 4.5))
    );
    let base = found
        .base_train
        .as_ref()
        .expect("the strategies as they stand");
    assert_eq!((base.n, base.profit), (14, 3.5));
    assert_eq!((found.fact_train.n, found.fact_train.profit), (14, 3.5));
    assert!(!found.holdout_loses);
    let train = got.checks.as_ref().expect("checks").train;
    // The best is a stretch with all its trades.
    assert_eq!((train.total, train.best, train.unknown), (7.0, 1.0, 0));
}

/// A gain made on one stretch is that stretch's, however many trades it made there.
#[test]
fn one_stretch_is_one_doing() {
    let got = run(Runs(|at, toy| match at {
        8 if toy == 1.0 => vec![5.0; 4],
        _ if at % 4 == 0 => vec![1.0, -0.5],
        _ => Vec::new(),
    }));
    assert_eq!(values(&got), pairs(&[("ToyA", "1")]));
    let train = got.checks.expect("checks").train;
    assert!(train.total > 0.0 && train.without_best() <= 0.0 && !train.survives());
}

/// An answer keeps the trades: half of what the strategies as they stand make.
#[test]
fn an_answer_may_not_win_by_not_trading() {
    let got = run(Runs(|at, toy| match at % 4 {
        0 if toy == 0.0 => vec![-1.0, -1.0],
        0 if at < 12 => vec![3.0],
        _ => Vec::new(),
    }));
    assert!(values(&got).is_empty());
}
