use std::collections::HashSet;
use std::sync::atomic::AtomicU64;

use moon_market_record::cut::{Bounds, Conditions, Shot, Turnover, TurnoverWindow};
use moon_market_record::fetch::bulk::{Cause, Event, File, Gap, Piece, Source, Trouble};
use moon_market_record::store::tiles::TileSource;
use moon_market_record::units::to_coins;
use moon_market_record::venue::{Brand, MarketKind};
use moon_tape_model::tape::{Side, Tick};

use super::super::desk::Book;
use super::*;

pub(in super::super) const DAY: i64 = 86_400_000;
const HOUR: i64 = 3_600_000;
/// 2026-11-01 UTC.
pub(in super::super) const START: i64 = 1_793_491_200_000;
const KEY: &str = "4:00000000";
const MARKET: &str = "SYN";

pub(in super::super) fn venue() -> Venue {
    Venue {
        brand: Brand::Binance,
        kind: MarketKind::Futures,
    }
}

/// An archive in memory with a file for so many days, whose files may be broken.
pub(in super::super) struct Fake {
    pub file_days: i64,
    tape: Vec<Tick>,
    /// Whether the time after a file's last print is told by the next file, as on Binance.
    leaves_ends_open: bool,
    /// Files whose checksum does not agree.
    damaged: HashSet<i64>,
    /// Files in the middle of which the line breaks, once each; then the reader gives up.
    breaks: Mutex<HashSet<i64>>,
    /// Time there is nothing for.
    missing: Coverage,
    fetched: Mutex<Vec<i64>>,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            file_days: 1,
            tape: Vec::new(),
            leaves_ends_open: true,
            damaged: HashSet::new(),
            breaks: Mutex::default(),
            missing: Coverage::none(),
            fetched: Mutex::default(),
        }
    }
}

impl Fake {
    fn new(tape: &[Tick]) -> Self {
        Self {
            tape: tape.to_vec(),
            ..Self::default()
        }
    }

    fn fetched(&self) -> Vec<i64> {
        std::mem::take(&mut self.fetched.lock().unwrap())
    }
}

impl Exchange for Fake {
    fn plan(
        &self,
        venue: Venue,
        market: &str,
        (from, to): (i64, i64),
        _: i64,
        _: &AtomicBool,
    ) -> Result<Plan, BulkError> {
        let (long, mut pieces) = (self.file_days * DAY, Vec::new());
        let mut file = (from - START).div_euclid(long);
        while START + file * long <= to {
            let (first, last) = (START + file * long, START + (file + 1) * long - 1);
            pieces.push(Piece {
                from_ms: first.max(from),
                to_ms: last.min(to),
                source: Source::File(File {
                    url: file.to_string(),
                    from_ms: first,
                    to_ms: last,
                    bytes: Some(1_000),
                }),
            });
            file += 1;
        }
        Ok(Plan {
            venue,
            market: market.to_owned(),
            pieces,
        })
    }

    fn read(
        &self,
        plan: &Plan,
        _: &Path,
        received: &Arc<AtomicU64>,
        stop: &AtomicBool,
        sink: &mut dyn FnMut(Event<'_>) -> ControlFlow<()>,
    ) -> Result<(), BulkError> {
        let mut told = |event: Event<'_>| match sink(event) {
            _ if stop.load(Ordering::Relaxed) => Err(BulkError::Stopped),
            ControlFlow::Break(()) => Err(BulkError::Stopped),
            ControlFlow::Continue(()) => Ok(()),
        };
        // The end of what has been told.
        let mut through = plan.pieces[0].from_ms - 1;
        for piece in &plan.pieces {
            let Source::File(File { url, .. }) = &piece.source else {
                unreachable!()
            };
            let file: i64 = url.parse().unwrap();
            self.fetched.lock().unwrap().push(file);
            let open = through + 1;
            let is_there = |tick: &&Tick| {
                let ms = tick.time_ms as i64;
                (piece.from_ms..=piece.to_ms).contains(&ms) && !self.missing.contains_ms(ms)
            };
            let ticks: Vec<Tick> = self.tape.iter().filter(is_there).copied().collect();
            let breaks = self.breaks.lock().unwrap().remove(&file);
            let holes = self
                .missing
                .clip(&Coverage::one((piece.from_ms, piece.to_ms)));
            let mut holes = holes.spans().iter().copied().peekable();
            for (n, chunk) in ticks.chunks(700).enumerate() {
                if breaks && n == 1 {
                    return Err(BulkError::Offline("no line".into()));
                }
                let mut chunk = chunk;
                while let Some((from, to)) =
                    holes.next_if(|hole| hole.0 <= chunk[chunk.len() - 1].time_ms as i64)
                {
                    let at = chunk.partition_point(|tick| (tick.time_ms as i64) < from);
                    told(Event::Prints {
                        ticks: &chunk[..at],
                        through_ms: from - 1,
                    })?;
                    told(Event::Gap(Gap {
                        from_ms: from,
                        to_ms: to,
                        cause: Cause::Missing { prints: 9 },
                    }))?;
                    (chunk, through) = (&chunk[at..], to);
                }
                if let Some(last) = chunk.last() {
                    through = last.time_ms as i64;
                    told(Event::Prints {
                        ticks: chunk,
                        through_ms: through,
                    })?;
                }
            }
            received.fetch_add(1_000, Ordering::Relaxed);
            if self.damaged.contains(&file) {
                through = piece.to_ms;
                told(Event::Gap(Gap {
                    from_ms: open.min(piece.from_ms),
                    to_ms: through,
                    cause: Cause::Damaged("its checksum".into()),
                }))?;
            } else if !self.leaves_ends_open && through < piece.to_ms {
                through = piece.to_ms;
                told(Event::Prints {
                    ticks: &[],
                    through_ms: through,
                })?;
            }
        }
        let to_ms = plan.pieces[plan.pieces.len() - 1].to_ms;
        match through < to_ms {
            true => told(Event::Prints {
                ticks: &[],
                through_ms: to_ms,
            }),
            false => Ok(()),
        }
    }

    fn trouble(&self) -> Vec<Trouble> {
        Vec::new()
    }
}

/// The jobs' file in memory; it may stop the work after so many entries.
#[derive(Default)]
struct Ledger {
    read: Mutex<Coverage>,
    kept: Mutex<Coverage>,
    entries_left: Mutex<Option<usize>>,
}

impl Ledger {
    fn note(&self, read: Option<(i64, i64)>, kept: &[(i64, i64)]) -> Result<(), Halt> {
        if let Some(left) = &mut *self.entries_left.lock().unwrap() {
            *left = left.checked_sub(1).ok_or(Halt::Stopped)?;
        }
        read.into_iter()
            .for_each(|span| self.read.lock().unwrap().add(span));
        kept.iter()
            .for_each(|&span| self.kept.lock().unwrap().add(span));
        Ok(())
    }
}

impl Book for Ledger {
    fn keep(&self, kept: &[(i64, i64)]) -> Result<(), Halt> {
        self.note(None, kept)
    }

    fn filed(&self, read: (i64, i64), kept: &[(i64, i64)]) -> Result<(), Halt> {
        self.note(Some(read), kept)
    }
}

/// A terminal with an empty store and one job for one coin.
struct Bench {
    dir: tempfile::TempDir,
    trades: TradeCache,
    ledger: Ledger,
    conditions: Conditions,
    value: TickValue,
    days: i64,
}

impl Bench {
    fn new(conditions: Conditions, days: i64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let trades = TradeCache::open_fixture(dir.path().join("trades.sqlite")).unwrap();
        Self {
            dir,
            trades,
            ledger: Ledger::default(),
            conditions,
            value: TickValue::Base,
            days,
        }
    }

    fn period(&self) -> (i64, i64) {
        (START, START + self.days * DAY - 1)
    }

    /// Go over what has not been read yet, as a job set going does.
    fn go(&self, fake: &Fake) -> Result<Found, Halt> {
        let (from, to) = self.period();
        let slot = Slot::new(MARKET, CoinState::Waiting);
        let stop = AtomicBool::new(false);
        let desk = Desk {
            trades: &self.trades,
            free: &|| u64::MAX,
            rest: &|_, _| Ok(()),
            klines: None,
            book: &self.ledger,
            slot: &slot,
            exchange: KEY,
            market: MARKET,
            venue: venue(),
            stop: &stop,
        };
        let read_before = self.ledger.read.lock().unwrap().clone();
        let wanted = plan::wanted((from, to), &read_before, &self.conditions);
        let held = self.trades.held(KEY, MARKET, from, to).unwrap();
        let task = plan::task(fake, (venue(), MARKET), &wanted, &held, 0, &stop).unwrap();
        let mut flow = Flow::new(&desk, &self.conditions, held, self.value);
        let again = |error, _: &mut Tries| match error {
            BulkError::Offline(_) => Ok(()),
            _ => Err(Halt::Stopped),
        };
        if let Err(halt) = read(
            fake,
            &mut flow,
            &task,
            self.dir.path(),
            &again,
            &AtomicU64::new(0),
        ) {
            flow.rescue();
            return Err(halt);
        }
        flow.finish()
    }

    /// Everything the store has, with who answered.
    fn stored(&self) -> (Coverage, Vec<(i64, u32, u32)>) {
        let mut spans = (self.trades)
            .read_waiting(KEY, MARKET, START - DAY, START + 99 * DAY)
            .unwrap();
        spans.sort_by_key(|span| span.from_ms);
        let covered = Coverage::from_spans(spans.iter().map(|span| (span.from_ms, span.to_ms)));
        (covered, bits(spans.iter().flat_map(|span| &span.ticks)))
    }

    fn kept(&self) -> Vec<(i64, i64)> {
        self.ledger.kept.lock().unwrap().spans().to_vec()
    }

    fn read(&self) -> Vec<(i64, i64)> {
        self.ledger.read.lock().unwrap().spans().to_vec()
    }
}

fn bits<'a>(ticks: impl Iterator<Item = &'a Tick>) -> Vec<(i64, u32, u32)> {
    let bits = |tick: &Tick| {
        (
            tick.time_ms as i64,
            tick.price.to_bits(),
            tick.qty.to_bits(),
        )
    };
    ticks.map(bits).collect()
}

fn inside(tape: &[Tick], spans: &[(i64, i64)]) -> Vec<(i64, u32, u32)> {
    let spans = Coverage::from_spans(spans.iter().copied());
    bits(
        tape.iter()
            .filter(|tick| spans.contains_ms(tick.time_ms as i64)),
    )
}

/// Four days of a coin with some fifty shots, one of them over the midnight in the middle.
fn tape() -> Vec<Tick> {
    let mut seed = 11u64;
    let mut next = move |below: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % below
    };
    let midnight = START + 2 * DAY;
    let mut out = Vec::new();
    let (mut ms, mut depth) = (START + 40_000, 0.0f32);
    while ms < START + 4 * DAY - 30 * 60_000 {
        let crosses = ms < midnight && ms + 12_000 > midnight;
        if crosses {
            ms = midnight - 600;
        } else {
            ms += next(24_000) as i64;
        }
        if crosses || next(290) == 0 {
            depth = 3.0;
        }
        let steps = if depth > 0.0 { 5 } else { 1 };
        for step in 0..steps {
            let price = 100.0 - depth * step as f32 / 4.0 + next(100) as f32 / 1_000.0;
            out.push(Tick {
                time_ms: ms as f64,
                price,
                qty: 1.0 + next(5_000) as f32 / 8.0,
                side: if next(2) == 0 { Side::Buy } else { Side::Sell },
            });
            ms += if steps > 1 { 300 } else { 0 };
        }
        depth = 0.0;
    }
    out
}

fn shots() -> Conditions {
    Conditions {
        shot: Shot {
            down: Bounds::at_least(2.0),
            ..Shot::default()
        },
        before_min: 5,
        after_min: 15,
        ..Conditions::default()
    }
}

/// A period without conditions: every print of it once, the collection of all of it, and nothing to
/// fetch the second time.
#[test]
fn a_whole_period_is_stored_and_not_fetched_again() {
    let (tape, bench) = (tape(), Bench::new(Conditions::default(), 4));
    let fake = Fake::new(&tape);
    let found = bench.go(&fake).unwrap();
    assert_eq!(found.reasons, []);
    let (covered, stored) = bench.stored();
    assert_eq!(covered.spans(), [bench.period()]);
    assert_eq!(stored, bits(tape.iter()));
    assert_eq!(
        (bench.kept(), bench.read()),
        (vec![bench.period()], vec![bench.period()])
    );
    assert_eq!(fake.fetched(), [0, 1, 2, 3]);
    // Another job over the same time, for another collection.
    *bench.ledger.read.lock().unwrap() = Coverage::none();
    *bench.ledger.kept.lock().unwrap() = Coverage::none();
    bench.go(&fake).unwrap();
    assert_eq!(fake.fetched(), [0i64; 0]);
    assert_eq!(
        (bench.kept(), bench.read()),
        (vec![bench.period()], vec![bench.period()])
    );
    assert_eq!(bench.stored().1.len(), tape.len());
}

/// A tape of a core's in the middle of the period stays as the core gave it, and the collection has
/// that time too.
#[test]
fn a_cores_own_tape_stays() {
    let (tape, bench) = (tape(), Bench::new(Conditions::default(), 2));
    let span = (START + 5 * HOUR, START + 6 * HOUR);
    let mut own: Vec<Tick> = tape.clone();
    own.retain(|tick| (span.0..=span.1).contains(&(tick.time_ms as i64)));
    own.iter_mut().for_each(|tick| tick.qty *= 3.0);
    let covered = Coverage::one(span);
    (bench.trades)
        .add(KEY, MARKET, covered, own.clone(), TileSource::Core)
        .unwrap();
    bench.go(&Fake::new(&tape)).unwrap();
    assert_eq!(bench.kept(), [bench.period()]);
    let spans = (bench.trades)
        .read_waiting(KEY, MARKET, span.0, span.1)
        .unwrap();
    let cores: Vec<_> = spans
        .iter()
        .filter(|of| of.source == TileSource::Core)
        .collect();
    assert_eq!(cores.len(), 1);
    assert_eq!(bits(cores[0].ticks.iter()), bits(own.iter()));
    let period = bench.period();
    assert_eq!(bench.stored().1.len(), inside(&tape, &[period]).len());
}

/// A file whose checksum does not agree at its end leaves no print behind, though all of them had
/// been handed over; the coin says so, and the next go brings that file alone.
#[test]
fn nothing_of_a_damaged_file_is_stored() {
    for conditions in [Conditions::default(), shots()] {
        let (tape, bench) = (tape(), Bench::new(conditions, 4));
        let mut fake = Fake::new(&tape);
        fake.damaged = [1].into();
        let found = bench.go(&fake).unwrap();
        assert!(matches!(worst(found), Some(Reason::Damaged(_))));
        let is_of_it = |ms: i64| (START + DAY..START + 2 * DAY).contains(&ms);
        assert!(bench.stored().1.iter().all(|print| !is_of_it(print.0)));
        fake.damaged.clear();
        fake.fetched();
        assert_eq!(bench.go(&fake).unwrap().reasons, []);
        let whole = Bench::new(conditions, 4);
        whole.go(&Fake::new(&tape)).unwrap();
        assert_eq!(bench.kept(), whole.kept());
        assert_eq!(bench.stored().1, whole.stored().1);
        let again: &[i64] = if conditions.keeps_all() {
            &[0, 1]
        } else {
            &[0, 1, 2]
        };
        assert_eq!(fake.fetched(), again);
    }
}

/// Broken lines, a stop at any moment and another go, days that another download has cut before: the
/// stretches and their prints come out as they do in one go.
#[test]
fn however_it_is_put_together_it_is_the_same() {
    let tape = tape();
    for conditions in [Conditions::default(), shots()] {
        let whole = Bench::new(conditions, 4);
        whole.go(&Fake::new(&tape)).unwrap();
        let expected = (whole.kept(), whole.stored().1);
        assert!(expected.0.len() > 10 || conditions.keeps_all());
        assert_eq!(expected.1, inside(&tape, &expected.0));
        // One lies over the midnight between two files.
        let midnight = START + 2 * DAY;
        let over = |span: &(i64, i64)| span.0 < midnight && span.1 > midnight;
        assert!(expected.0.iter().any(over));

        let broken = Bench::new(conditions, 4);
        let fake = Fake::new(&tape);
        *fake.breaks.lock().unwrap() = [0, 2].into();
        broken.go(&fake).unwrap();
        assert_eq!((broken.kept(), broken.stored().1), expected);
        // The second day once more: whether it was quiet after its last print only the third tells.
        assert_eq!(fake.fetched(), [0, 0, 1, 2, 1, 2, 3]);

        for entries in 0..5 {
            let stopped = Bench::new(conditions, 4);
            *stopped.ledger.entries_left.lock().unwrap() = Some(entries);
            let _ = stopped.go(&Fake::new(&tape));
            *stopped.ledger.entries_left.lock().unwrap() = None;
            stopped.go(&Fake::new(&tape)).unwrap();
            assert_eq!((stopped.kept(), stopped.stored().1), expected, "{entries}");
        }

        // The second day is held already, and only cut pieces of the third.
        let partly = Bench::new(conditions, 4);
        let day = |n: i64| (START + n * DAY, START + (n + 1) * DAY - 1);
        let hold = |bench: &Bench, span: (i64, i64)| {
            let mut own = tape.clone();
            own.retain(|tick| (span.0..=span.1).contains(&(tick.time_ms as i64)));
            let covered = Coverage::one(span);
            (bench.trades)
                .add(KEY, MARKET, covered, own, TileSource::Core)
                .unwrap();
        };
        hold(&partly, day(1));
        let third = Coverage::from_spans(expected.0.iter().copied()).clip(&Coverage::one(day(2)));
        third
            .spans()
            .iter()
            .take(5)
            .for_each(|&span| hold(&partly, span));
        let fake = Fake::new(&tape);
        partly.go(&fake).unwrap();
        assert_eq!(partly.kept(), expected.0);
        // Without conditions the cut pieces are the whole third day.
        let missing: &[i64] = if conditions.keeps_all() {
            &[0, 3]
        } else {
            &[0, 2, 3]
        };
        assert_eq!(fake.fetched(), missing);
        let of_kept: Vec<_> = (partly.stored().1.into_iter())
            .filter(|print| {
                expected
                    .0
                    .iter()
                    .any(|span| (span.0..=span.1).contains(&print.0))
            })
            .collect();
        assert_eq!(of_kept, expected.1);
    }
}

/// Where the exchange itself has a hole the stretches end at it, the hole is not asked for again,
/// and a tape the store has over it is taken all the same.
#[test]
fn a_hole_of_the_exchanges_is_no_failure() {
    let tape = tape();
    let hole = (START + 30 * HOUR, START + 33 * HOUR);
    let mut fake = Fake::new(&tape);
    fake.missing = Coverage::one(hole);
    let bench = Bench::new(Conditions::default(), 4);
    let own = (START + 31 * HOUR, START + 32 * HOUR);
    (bench.trades)
        .add(
            KEY,
            MARKET,
            Coverage::one(own),
            Vec::new(),
            TileSource::Core,
        )
        .unwrap();
    let found = bench.go(&fake).unwrap();
    assert_eq!(worst(found), None);
    let (from, to) = bench.period();
    assert_eq!(bench.kept(), [(from, hole.0 - 1), own, (hole.1 + 1, to)]);
    assert_eq!(bench.read(), [(from, to)]);
}

/// Contracts are stored as the exchange counts them, and the money the conditions go by is told in
/// coins.
#[test]
fn contracts_are_stored_as_they_are_counted() {
    let tape = tape();
    let conditions = Conditions {
        turnover: Turnover {
            traded: Bounds::at_least(1_200.0),
            over: TurnoverWindow::Min1,
        },
        before_min: 1,
        after_min: 1,
        ..Conditions::default()
    };
    let value = TickValue::LinearContracts {
        coins_per_contract: 0.01,
        step: 0.0,
    };
    let mut contracts = Bench::new(conditions, 2);
    contracts.value = value;
    contracts.go(&Fake::new(&tape)).unwrap();
    let kept = contracts.kept();
    assert_eq!(contracts.stored().1, inside(&tape, &kept));
    let mut in_coins = tape.clone();
    assert!(to_coins(&mut in_coins, TileSource::Venue, value));
    let coins = Bench::new(conditions, 2);
    coins.go(&Fake::new(&in_coins)).unwrap();
    assert!(!kept.is_empty());
    assert_eq!(kept, coins.kept());
}

/// Older tapes are not worth a download: at the ceiling it stops with the reason, and what was held
/// is there.
#[test]
fn a_full_store_stops_the_work() {
    let tape = tape();
    let mut bench = Bench::new(Conditions::default(), 4);
    let path = bench.dir.path().join("small.sqlite");
    bench.trades = TradeCache::open_with_ceiling(path, || Some(40_000)).unwrap();
    let own = (START - 5 * HOUR, START - 4 * HOUR);
    (bench.trades)
        .add(
            KEY,
            MARKET,
            Coverage::one(own),
            Vec::new(),
            TileSource::Core,
        )
        .unwrap();
    let end = bench.go(&Fake::new(&tape));
    assert!(matches!(end, Err(Halt::Job(Why::NoRoom { .. }))), "{end:?}");
    assert!(bench.stored().0.contains(own));
}

/// A coin the exchange never had is not one whose last hours are to come, and a hole of the
/// exchange's is nothing to say of a coin that is there.
#[test]
fn the_reason_that_explains_most_is_told() {
    let of = |any, reasons: &[Reason]| {
        worst(Found {
            any,
            reasons: reasons.to_vec(),
            ..Found::default()
        })
    };
    let refused = Reason::Refused("HTTP 400".into());
    let absent = [Reason::NoTrades, Reason::NotYet];
    assert_eq!(of(false, &absent), Some(Reason::NoTrades));
    assert_eq!(of(true, &absent), Some(Reason::NotYet));
    assert_eq!(of(true, &absent[..1]), None);
    assert_eq!(of(false, &[Reason::NotYet, refused.clone()]), Some(refused));
}

/// Without a connection a coin is waited for however long it takes; one that fails while others get
/// through, or whose host answers with errors, is given up.
#[test]
fn only_a_coin_that_is_at_fault_is_given_up() {
    let through = AtomicU64::new(7);
    let mut tries = Tries::since(&through);
    // The others' last portions, and then nobody's.
    through.fetch_add(3, Ordering::Relaxed);
    assert!((0..50).all(|_| !tries.failed("io: no route", &through)));
    let mut tries = Tries::since(&through);
    let mut tried = 0;
    while !tries.failed("io: reset", &through) {
        through.fetch_add(1, Ordering::Relaxed);
        tried += 1;
    }
    assert_eq!(tried, 2);
    let mut tries = Tries::since(&through);
    let failed: Vec<bool> = (0..4).map(|_| tries.failed("HTTP 503", &through)).collect();
    assert_eq!(failed, [false, false, false, true]);
}
