use std::time::Duration;

use super::*;
use moon_market_record::store::tiles::TileSource;
use moon_market_record::store::trade::encode_prints;
use moon_tape_model::tape::{Side, Tick};

const WAIT: Duration = Duration::from_secs(60);
const ALL: (i64, i64) = (i64::MIN, i64::MAX);

fn key(market: &str) -> Market {
    ("4:00000000".into(), market.into())
}

/// Prints a hundred milliseconds apart that do not pack small.
fn prints(from_ms: i64, to_ms: i64) -> Vec<Tick> {
    (from_ms..=to_ms)
        .step_by(100)
        .map(|at| Tick {
            time_ms: at as f64,
            price: 1.0 + (at * 7_919 % 10_007) as f32 / 3.0,
            qty: (at * 104_729 % 1_000_003) as f32 / 7.0,
            side: Side::Buy,
        })
        .collect()
}

/// A store of its own, and the weights of it.
struct Bench {
    _dir: tempfile::TempDir,
    cache: TradeCache,
    path: PathBuf,
    weights: TapeWeights,
}

type Trades = fn(&Inventory) -> anyhow::Result<KeepMap>;

impl Bench {
    fn new(saved: fn() -> anyhow::Result<KeepMap>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trades.sqlite");
        let cache = TradeCache::open_with_ceiling_sparing(path.clone(), || None, saved).unwrap();
        Self {
            _dir: dir,
            cache,
            path,
            weights: TapeWeights::default(),
        }
    }

    fn put(&self, market: &str, from_ms: i64, to_ms: i64) {
        let (exchange, market) = key(market);
        let ticks = prints(from_ms, to_ms);
        self.cache
            .insert(&exchange, &market, from_ms, to_ms, ticks, TileSource::Venue);
        self.cache.sync(WAIT).unwrap();
    }

    fn store<'a>(
        &self,
        trades: &'a Trades,
        collections: fn() -> anyhow::Result<Collections>,
    ) -> Store<'a> {
        Store {
            cache: self.cache.clone(),
            path: self.path.clone(),
            trades,
            collections,
            forget: || (),
        }
    }

    fn content(&self, market: &str) -> Vec<(i64, i64, String)> {
        let (exchange, market) = key(market);
        let spans = self.cache.read_waiting(&exchange, &market, ALL.0, ALL.1);
        (spans.unwrap().into_iter())
            .map(|span| (span.from_ms, span.to_ms, encode_prints(&span.ticks)))
            .collect()
    }
}

/// Collection 1 holds OWN whole and the first half of SHARED; collection 2 the second quarter of
/// SHARED on; 3 nothing that is there.
fn collections() -> anyhow::Result<Collections> {
    let of = |market: &str, span| (key(market), Coverage::one(span));
    Ok(BTreeMap::from([
        (
            1,
            KeepMap::from([of("OWN", ALL), of("SHARED", (0, 50_000))]),
        ),
        (2, KeepMap::from([of("SHARED", (25_000, 100_000))])),
        (3, KeepMap::from([of("ABSENT", ALL)])),
    ]))
}

fn joined(of: Collections) -> KeepMap {
    let mut out = KeepMap::new();
    for held in of.into_values() {
        trade_cache::join_stretches(&mut out, held);
    }
    out
}

fn all_saved() -> anyhow::Result<KeepMap> {
    collections().map(joined)
}

/// A trade on the first quarter of SHARED, and one on TRADED.
fn trades(_: &Inventory) -> anyhow::Result<KeepMap> {
    let keep = [("SHARED", (0, 25_000)), ("TRADED", (0, 60_000))];
    Ok((keep.map(|(market, span)| (key(market), Coverage::one(span)))).into())
}

fn filled(saved: fn() -> anyhow::Result<KeepMap>) -> Bench {
    let bench = Bench::new(saved);
    for market in ["OWN", "SHARED", "TRADED", "NOBODYS"] {
        bench.put(market, 0, 99_999);
        bench.put(market, 200_000, 299_999);
    }
    bench
}

/// What a collection is said to free is what a cleaning takes more once it is deleted, to a hundredth;
/// what is said to stay names its holders; and no print of theirs changes.
///
/// Breakage: a figure that counts a stretch two collections hold as freed with either, or one the
/// cleaning does not agree with.
#[test]
fn the_promise_is_what_goes() {
    fn without_first() -> anyhow::Result<Collections> {
        let mut left = collections()?;
        left.remove(&1);
        Ok(left)
    }
    fn saved_without_first() -> anyhow::Result<KeepMap> {
        without_first().map(joined)
    }
    // The first collection is deleted already for the store, and not yet for the figures.
    let bench = filled(saved_without_first);
    let trades: Trades = trades;
    let before = bench
        .weights
        .count_in(&bench.store(&trades, collections))
        .unwrap();
    let (first, second) = (&before.collections[&1], &before.collections[&2]);
    assert!(before.nobodys > 0 && first.freed > 0);
    assert_eq!(before.collections[&3], Weight::default());
    // Of SHARED the first quarter is a trade's and the second the other collection's too.
    assert!(first.trades > 0 && first.shared[&2] > 0);
    assert_eq!(first.shared, BTreeMap::from([(2, first.shared[&2])]));
    assert_eq!(second.shared[&1], first.shared[&2]);
    assert!(first.freed < first.bytes && first.bytes < before.bytes);

    let trimmed = bench.content("OWN");
    assert_eq!(trimmed.len(), 2);
    let mut kept: Vec<_> = ["SHARED", "TRADED"]
        .map(|market| bench.content(market))
        .into();
    let done = bench
        .weights
        .clean_in(&bench.store(&trades, without_first))
        .unwrap();
    let near = |one: i64, other: i64| (one - other).abs() * 100 <= other;
    let promised = before.nobodys + first.freed;
    assert!(near(done.freed, promised), "{} of {promised}", done.freed);
    assert_eq!(done.shortened, Ok(()));
    assert!((done.file_bytes.0 - done.file_bytes.1) as i64 >= done.freed * 9 / 10);
    assert!(bench.content("OWN").is_empty() && bench.content("NOBODYS").is_empty());
    let after = bench.weights.snapshot().figures.unwrap();
    assert_eq!((after.nobodys, after.bytes), (0, before.bytes - done.freed));
    // The other one weighs what it did, and holds alone what the two shared.
    let alone = &after.collections[&2];
    assert!(near(alone.bytes, second.bytes) && near(alone.trades, second.trades));
    assert!(alone.freed > second.freed && alone.shared.is_empty());
    // What the trade and the other collection hold of them is there, print by print.
    kept[0].truncate(1);
    assert_eq!(bench.content("SHARED"), kept[0]);
    let (from_ms, to_ms) = (0, 60_000);
    let prints = encode_prints(&prints(from_ms, to_ms));
    assert_eq!(bench.content("TRADED"), [(from_ms, to_ms, prints)]);
}

/// Where the owners or the collections cannot be read nothing goes, and the answer says why.
#[test]
fn nothing_goes_where_the_owners_are_not_known() {
    fn unread(_: &Inventory) -> anyhow::Result<KeepMap> {
        anyhow::bail!("the report is closed")
    }
    let (known, unread): (Trades, Trades) = (trades, unread);
    let bench = filled(all_saved);
    bench
        .weights
        .count_in(&bench.store(&known, collections))
        .unwrap();
    let error = bench.weights.clean_in(&bench.store(&unread, collections));
    assert!(format!("{:#}", error.unwrap_err()).contains("the report is closed"));
    assert_eq!(bench.content("NOBODYS").len(), 2);
    let shown = bench.weights.snapshot();
    let state = lock(&bench.weights.state);
    assert!(
        state.counted.is_some(),
        "a later cleaning still goes by the figures shown"
    );
    drop(state);
    assert!(shown.failed.unwrap().contains("the report is closed"));
    assert!(
        shown.figures.is_some(),
        "the last figures stay beside the failure"
    );

    let bench = filled(|| anyhow::bail!("the sets are closed"));
    let error = bench.weights.clean_in(&bench.store(&known, collections));
    assert!(format!("{:#}", error.unwrap_err()).contains("the sets are closed"));
    assert_eq!(bench.content("NOBODYS").len(), 2);
}

/// A later count takes in what was filed, cut and claimed since, and comes to what a first count of
/// the same store does.
///
/// Breakage: a market remembered though its tape or its owner moved.
#[test]
fn a_later_count_is_a_first_one() {
    fn fewer(inventory: &Inventory) -> anyhow::Result<KeepMap> {
        let mut claims = trades(inventory)?;
        claims.remove(&key("TRADED"));
        Ok(claims)
    }
    let bench = filled(all_saved);
    let (first, later): (Trades, Trades) = (trades, fewer);
    let before = bench
        .weights
        .count_in(&bench.store(&first, collections))
        .unwrap();
    bench.put("NOBODYS", 400_000, 499_999);
    assert!(bench.weights.is_behind());
    let revision = bench.weights.revision();
    let after = bench
        .weights
        .count_in(&bench.store(&later, collections))
        .unwrap();
    assert!(bench.weights.revision() > revision);
    assert!(after.bytes > before.bytes && after.trades < before.trades);
    let again = TapeWeights::default().count_in(&bench.store(&later, collections));
    assert_eq!(*after, *again.unwrap());
}

/// The kept prints of a store by one number, for [`a_large_store`].
fn sum_of(cache: &TradeCache, keep: &KeepMap) -> (usize, u64) {
    let mut markets: Vec<_> = keep.iter().collect();
    markets.sort_by_key(|(market, _)| *market);
    let (mut prints, mut hash) = (0, DefaultHasher::new());
    for ((exchange, market), held) in markets {
        for span in cache
            .read_waiting(exchange, market, ALL.0, ALL.1)
            .expect("the store answers")
        {
            let inside = held.clip(&Coverage::one((span.from_ms, span.to_ms)));
            for &(from_ms, to_ms) in inside.spans() {
                let ticks = span.ticks.iter();
                for tick in ticks.filter(|t| (from_ms..=to_ms).contains(&(t.time_ms as i64))) {
                    let of = (
                        tick.time_ms.to_bits(),
                        tick.price.to_bits(),
                        tick.qty.to_bits(),
                    );
                    of.hash(&mut hash);
                    prints += 1;
                }
            }
        }
    }
    (prints, hash.finish())
}

/// What a count and a cleaning cost on a store of gigabytes, and that a cleaning killed on its way
/// leaves a store a second one finishes.
///
/// `MOON_TAPE_BENCH_DIR` is where the store is, `MOON_TAPE_BENCH_STEP` what to do in this process:
/// `make` it (`MOON_TAPE_BENCH_ROWS` of some 55 KB, 40 000), `count` it twice, or `clean` it with
/// its first collection deleted. Each prints the sum of what the trades and the second collection
/// hold: the same number after every step.
#[test]
#[ignore = "writes gigabytes into MOON_TAPE_BENCH_DIR"]
fn a_large_store() {
    const MARKETS: i64 = 600;
    const ROW_MS: i64 = 600_000;
    /// The rows of a market lie together in the file, as tapes are filed.
    const EVERY_MS: i64 = 2 * ROW_MS;
    fn name(at: i64) -> Market {
        key(&format!("M{at:03}USDT"))
    }
    fn both() -> Collections {
        let all = |markets: std::ops::Range<i64>| {
            markets.map(|at| (name(at), Coverage::one(ALL))).collect()
        };
        BTreeMap::from([(1, all(0..480)), (2, all(470..490))])
    }
    fn second() -> Collections {
        both().into_iter().skip(1).collect()
    }
    /// A trade in every second row, on a part of it: what a year of trades no catalog places comes to.
    fn trades(_: &Inventory) -> anyhow::Result<KeepMap> {
        let rows = |at: i64| {
            let rows = (0..200).step_by(2).map(move |row| row * EVERY_MS + at);
            Coverage::from_spans(rows.map(|from| (from + 60_000, from + ROW_MS / 2)))
        };
        let keep = (0..MARKETS).map(|at| (name(at), rows(at))).collect();
        Ok(keep)
    }

    let dir = PathBuf::from(std::env::var_os("MOON_TAPE_BENCH_DIR").expect("MOON_TAPE_BENCH_DIR"));
    let step = std::env::var("MOON_TAPE_BENCH_STEP").expect("MOON_TAPE_BENCH_STEP");
    let rows: i64 = std::env::var("MOON_TAPE_BENCH_ROWS")
        .map_or(40_000, |rows| rows.parse().expect("a number"));
    let path = dir.join("trades.sqlite");
    let started = std::time::Instant::now();
    let cache =
        TradeCache::open_with_ceiling_sparing(path.clone(), || None, || Ok(joined(second())))
            .unwrap();
    cache.sync(Duration::from_secs(600)).unwrap();
    println!("open: {:?}", started.elapsed());
    if step == "make" {
        for row in 0..rows {
            let each = rows / MARKETS;
            let (at, nth) = (row / each % MARKETS, row % each);
            let from_ms = nth * EVERY_MS + at;
            let (exchange, market) = name(at);
            let to_ms = from_ms + ROW_MS - 1;
            let ticks = prints(from_ms, to_ms);
            cache.insert(&exchange, &market, from_ms, to_ms, ticks, TileSource::Venue);
        }
        cache.sync(Duration::from_secs(600)).unwrap();
        println!("made: {:?}, {} bytes", started.elapsed(), disk_bytes(&path));
    }
    let trades: Trades = trades;
    let weights = TapeWeights::default();
    let collections = if step == "clean" {
        || Ok(second())
    } else {
        || Ok(both())
    };
    let store = Store {
        cache: cache.clone(),
        path: path.clone(),
        trades: &trades,
        collections,
        forget: || (),
    };
    for time in ["first", "second"] {
        let started = std::time::Instant::now();
        let figures = weights.count_in(&store).unwrap();
        println!("{time} count: {:?}, {figures:?}", started.elapsed());
    }
    if step == "clean" {
        println!("cleaning");
        let started = std::time::Instant::now();
        let slowest = std::thread::scope(|scope| {
            let cleaning = scope.spawn(|| {
                let store = Store {
                    cache: cache.clone(),
                    path: path.clone(),
                    trades: &trades,
                    collections,
                    forget: || (),
                };
                weights.clean_in(&store).unwrap()
            });
            // What a chart waits for meanwhile.
            let mut slowest = Duration::ZERO;
            while !cleaning.is_finished() {
                let asked = std::time::Instant::now();
                cache.held(&name(599).0, &name(599).1, 0, 1);
                slowest = slowest.max(asked.elapsed());
                std::thread::sleep(Duration::from_millis(5));
            }
            println!(
                "cleaned: {:?}, {:?}",
                started.elapsed(),
                cleaning.join().unwrap()
            );
            slowest
        });
        println!("a read waited at most {slowest:?}");
    }
    let mut keep = joined(second());
    trade_cache::join_stretches(&mut keep, trades(&store.inventory().unwrap()).unwrap());
    println!("kept: {:?}", sum_of(&cache, &keep));
}
