use std::path::PathBuf;
use std::time::Duration;

use moon_core::db::backtest_sets::{RUN_UP_MS, SetMarket, Stretch};
use moon_core::feed::types::{Side, Tick};
use moon_core::market::ChartCandle;
use moon_core::market::cut::{Bounds, Conditions, Shot, Turnover, TurnoverWindow};
use moon_core::market::trade_replay::trade_cache::TradeCache;
use moon_core::market::trade_replay::venue_caps::TickValue;
use moon_core::market::trade_replay::{Coverage, TileSource};

use super::{Beside, Found, Refusal, sift, sift_on};

const MIN: i64 = 60_000;
/// Binance futures.
const COINS: &str = "4:00000000";

fn at(market: &str) -> SetMarket {
    SetMarket {
        exchange: COINS.into(),
        market: market.into(),
    }
}

fn stretch(market: &str, from_ms: i64, to_ms: i64) -> Stretch {
    Stretch {
        at: at(market),
        from_ms,
        to_ms,
    }
}

/// A print a second at 100, and at 95 in the seconds told.
fn prints(from_ms: i64, to_ms: i64, shots: &[i64]) -> Vec<Tick> {
    (from_ms..=to_ms)
        .step_by(1_000)
        .map(|at| Tick {
            time_ms: at as f64,
            price: if shots.contains(&at) { 95.0 } else { 100.0 },
            qty: 1.0,
            side: Side::Buy,
        })
        .collect()
}

/// A store of its own.
struct Bench {
    dir: PathBuf,
    cache: Option<TradeCache>,
}

impl Drop for Bench {
    fn drop(&mut self) {
        // The file is let go of before its folder is deleted.
        if let Some(cache) = self.cache.take() {
            let _ = cache.close_fixture(Duration::from_secs(60));
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Bench {
    fn new(name: &str) -> Self {
        let dir = format!("moon-sift-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(dir);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Without a ceiling: on a disk that is nearly full the terminal's own would let the tapes go.
        let cache = TradeCache::open_evictable(dir.join("trades.sqlite")).unwrap();
        let cache = Some(cache);
        Self { dir, cache }
    }

    fn path(&self) -> PathBuf {
        self.dir.join("trades.sqlite")
    }

    /// File a tape, in rows of ten minutes as a recorder leaves them.
    fn put(&self, market: &str, (from_ms, to_ms): (i64, i64), shots: &[i64], source: TileSource) {
        let cache = self.cache.as_ref().unwrap();
        let mut from = from_ms;
        while from <= to_ms {
            let to = (from + 10 * MIN - 1).min(to_ms);
            let ticks = prints(from_ms, to_ms, shots);
            let ticks = ticks.into_iter();
            let inside = |tick: &Tick| (from..=to).contains(&(tick.time_ms as i64));
            cache.insert(
                COINS,
                market,
                from,
                to,
                ticks.filter(inside).collect(),
                source,
            );
            from = to + 1;
        }
        cache.sync(Duration::from_secs(60)).unwrap();
    }

    fn sift(&self, of: &[Stretch], by: &Conditions, worth: Option<TickValue>) -> Found {
        let beside = Beside {
            worth: &|_| worth,
            before: &|_, _| Vec::<ChartCandle>::new(),
        };
        let found = sift(&self.path(), of, by, beside, &|_| true);
        found.unwrap().expect("nobody stopped it")
    }
}

fn shots() -> Conditions {
    Conditions {
        shot: Shot {
            down: Bounds::at_least(3.0),
            ..Shot::default()
        },
        ..Conditions::default()
    }
}

/// The stretches around the shots are kept, clipped to what the collection holds, and what goes is the
/// rest of it: a stretch the store holds in part goes with its missing part.
///
/// Mutation: hand over what the cutter cut unclipped, and a set "cut out of" another holds tape the
/// other never had; or leave the missing part out of what goes, and the source keeps naming it.
#[test]
fn what_is_kept_is_a_part_of_the_collection_and_the_rest_goes() {
    let bench = Bench::new("part");
    let (day, shot) = (300 * MIN, 100 * MIN);
    let late = 292 * MIN;
    bench.put("ACE", (0, day), &[shot, late], TileSource::Venue);
    let of = [
        stretch("ACE", 95 * MIN, 280 * MIN),
        // The store holds this one up to 300 minutes.
        stretch("ACE", 285 * MIN, 310 * MIN),
        stretch("FET", 0, MIN),
    ];
    let found = bench.sift(&of, &shots(), None);
    // From ten minutes before the shot, but not from before the stretch; to half an hour after it.
    let kept = [
        stretch("ACE", 95 * MIN, shot + 30 * MIN),
        stretch("ACE", 285 * MIN, day),
    ];
    assert_eq!(found.kept, kept);
    let gone = &found.gone[&at("ACE")];
    let rest = [(shot + 30 * MIN + 1, 280 * MIN), (day + 1, 310 * MIN)];
    assert_eq!(gone.spans(), rest);
    assert_eq!(found.gone[&at("FET")].spans(), [(0, MIN)]);
    assert_eq!((found.tapes, found.missing), (2, 2));
    assert!(found.refused.is_empty());
}

/// What is told to weigh so much weighs that much: the run-up before each stretch counts, once where
/// it overlaps the stretch before.
///
/// Mutation: weigh the bare stretches, or add their run-ups up one by one, and the figure told before
/// the save is another than the one in the table after it.
#[test]
fn the_weight_is_the_one_the_sets_are_told_with() {
    let bench = Bench::new("weight");
    let shots_at = [50 * MIN, 95 * MIN];
    bench.put("ACE", (0, 200 * MIN), &shots_at, TileSource::Venue);
    let found = bench.sift(&[stretch("ACE", 0, 200 * MIN)], &shots(), None);
    // 40..80 and 85..125: the run-up of the second begins inside the first.
    assert_eq!(found.kept.len(), 2);
    let held = Coverage::from_spans([(40 * MIN - RUN_UP_MS, 125 * MIN)]);
    let path = bench.path();
    let mut file = super::TapeFile::open(&path).unwrap();
    let rows = file.market_rows(&(COINS.into(), "ACE".into())).unwrap();
    let weigh = |held: &Coverage| -> i64 {
        let of = |row| rows.kept_bytes(row, &[super::part_of(row, held)]).unwrap()[0];
        rows.rows.iter().map(of).sum()
    };
    assert_eq!(found.bytes, weigh(&held));
    assert_eq!(found.of_bytes, weigh(&Coverage::one((0, 200 * MIN))));
    assert!(0 < found.bytes && found.bytes < found.of_bytes);
}

/// A volume needs coins. A market whose contract nobody can size is refused by name, its stretches stay
/// with the collection, and the rest is judged; a condition on the price alone judges it all.
///
/// Mutation: judge it by the numbers as they are, and contracts are taken for coins.
#[test]
fn a_market_nobody_can_size_is_refused_for_a_volume_and_not_for_a_price() {
    let bench = Bench::new("unsized");
    let shot = 100 * MIN;
    bench.put("ACE", (0, 200 * MIN), &[shot], TileSource::Venue);
    let of = [stretch("ACE", 0, 200 * MIN)];
    let mut by = shots();
    assert_eq!(bench.sift(&of, &by, None).kept.len(), 1);
    by.turnover = Turnover {
        traded: Bounds::at_least(1_000.0),
        over: TurnoverWindow::Min1,
    };
    for worth in [None, Some(TickValue::Unknown)] {
        let found = bench.sift(&of, &by, worth);
        assert_eq!(found.refused, [(at("ACE"), Refusal::Unsized)]);
        assert!(found.kept.is_empty() && found.gone.is_empty());
        assert!(found.of_bytes > 0);
    }
    let found = bench.sift(&of, &by, Some(TickValue::Base));
    assert_eq!((found.kept.len(), found.refused.len()), (1, 0));
    // Nothing is known of the minute before the tape.
    assert_eq!(found.blind, 1);
}

/// A count that is told to stop comes to nothing.
///
/// Mutation: hand over what was found by then, and a set of half the coins is saved as whole.
#[test]
fn a_stopped_count_finds_nothing() {
    let bench = Bench::new("stopped");
    bench.put("ACE", (0, 200 * MIN), &[100 * MIN], TileSource::Venue);
    let beside = Beside {
        worth: &|_| None,
        before: &|_, _| Vec::new(),
    };
    let path = bench.path();
    let of = [stretch("ACE", 0, 200 * MIN)];
    let stopped = sift(&path, &of, &shots(), beside, &|step| step.done == 0);
    assert_eq!(stopped.unwrap(), None);
}

/// The answer is the same on one thread and on many, what could not be judged included, and how far it
/// is only grows; told to stop, all of them stop.
///
/// Mutation: put the markets together as they come, or tell how far each thread is by itself.
#[test]
fn the_answer_does_not_hang_on_the_threads() {
    let bench = Bench::new("threads");
    let names: Vec<String> = (0..24).map(|n| format!("M{n:02}")).collect();
    let mut of = Vec::new();
    for (n, name) in names.iter().enumerate() {
        let n = n as i64;
        let to = (100 + 10 * (n % 7)) * MIN;
        bench.put(name, (0, to), &[(40 + n) * MIN], TileSource::Venue);
        // Some of it the store does not hold, and of one market nothing.
        of.push(stretch(name, 5 * MIN, to + (n % 3) * MIN));
    }
    of.push(stretch("NONE", 0, MIN));
    let mut by = shots();
    by.turnover = Turnover {
        traded: Bounds::at_least(1_000.0),
        over: TurnoverWindow::Min1,
    };
    let told = std::sync::Mutex::new(Vec::new());
    let count = |threads: usize, stop_at: usize| {
        told.lock().unwrap().clear();
        let beside = Beside {
            worth: &|at| (at.market != "M05").then_some(TickValue::Base),
            before: &|_, _| Vec::<ChartCandle>::new(),
        };
        let step = |step: moon_core::market::share::Step| {
            let mut told = told.lock().unwrap();
            told.push(step.done);
            told.len() < stop_at
        };
        sift_on(threads, &bench.path(), &of, &by, beside, &step).unwrap()
    };
    let one = count(1, usize::MAX).expect("nobody stopped it");
    assert_eq!(one.refused, [(at("M05"), Refusal::Unsized)]);
    assert!(one.kept.len() >= 20 && one.missing > 1 && one.blind == 23);
    for threads in [2, 8, 64] {
        assert_eq!(count(threads, usize::MAX).as_ref(), Some(&one), "{threads}");
        assert!(told.lock().unwrap().is_sorted(), "{threads}");
    }
    assert_eq!(count(8, 40), None);
    assert_eq!(
        told.lock().unwrap().len(),
        40,
        "nobody goes on after the stop"
    );
}

/// What a count costs on a store of gigabytes, on one thread and on as many as it takes.
///
/// `MOON_SIFT_DB` is the file, by 3 % shots: every stretch in it is the collection.
#[test]
#[ignore = "needs a store of gigabytes in MOON_SIFT_DB"]
fn a_large_count() {
    let path = PathBuf::from(std::env::var_os("MOON_SIFT_DB").expect("MOON_SIFT_DB"));
    let held = super::TapeFile::open(&path).unwrap().coverage().unwrap();
    let of: Vec<Stretch> = (held.iter())
        .flat_map(|((exchange, market), held)| {
            held.spans().iter().map(move |&(from_ms, to_ms)| Stretch {
                at: SetMarket {
                    exchange: exchange.clone(),
                    market: market.clone(),
                },
                from_ms,
                to_ms,
            })
        })
        .collect();
    let mut answers = Vec::new();
    for threads in [1, 4, 8, super::reading_threads()] {
        let beside = Beside {
            worth: &|_| None,
            before: &|_, _| Vec::new(),
        };
        let started = std::time::Instant::now();
        let found = sift_on(threads, &path, &of, &shots(), beside, &|_| true).unwrap();
        let found = found.unwrap();
        println!(
            "{threads} thread(s): {:?}, {} of {} bytes in {} stretches",
            started.elapsed(),
            found.bytes,
            found.of_bytes,
            found.kept.len()
        );
        answers.push(found);
    }
    assert!(answers.windows(2).all(|two| two[0] == two[1]));
}
