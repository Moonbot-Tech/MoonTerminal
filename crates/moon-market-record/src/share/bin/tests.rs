use super::super::tests::{HOUR, MINUTE, NOON, bits, market, stretch};
use super::*;

/// How a chart of any version is put together, apart from the writer: the reader is held against
/// the layout and not against what is written here.
#[derive(Clone)]
pub(in crate::share) struct Raw {
    pub version: i32,
    pub name: &'static str,
    pub coin: &'static str,
    pub market: &'static str,
    /// On the file's own clock.
    pub prints: Vec<(f64, f64, f64)>,
    pub ticker: Vec<f64>,
    pub orders: usize,
    pub buckets: usize,
    pub marks: usize,
}

impl Raw {
    /// Prints of a market whose moments are `minutes` ahead of UTC.
    pub(in crate::share) fn of(ticks: &[Tick], minutes: i64) -> Self {
        let print = |tick: &Tick| {
            let sold = tick.side == Side::Sell;
            let qty = f64::from(tick.qty);
            (
                tick.time_ms + (minutes * MINUTE) as f64,
                f64::from(tick.price),
                if sold { -qty } else { qty },
            )
        };
        Self {
            version: 33,
            name: "USDT-BTC",
            coin: "BTC",
            market: "BTCUSDT",
            prints: ticks.iter().map(print).collect(),
            ticker: Vec::new(),
            orders: 0,
            buckets: 0,
            marks: 0,
        }
    }

    pub(in crate::share) fn bytes(&self) -> Vec<u8> {
        let v = self.version;
        let mut out = Vec::new();
        let text = |out: &mut Vec<u8>, text: &str| {
            let units: Vec<u16> = text.encode_utf16().collect();
            out.extend((units.len() as u16).to_le_bytes());
            units.iter().for_each(|unit| out.extend(unit.to_le_bytes()));
        };
        let count = |out: &mut Vec<u8>, count: usize| out.extend((count as i32).to_le_bytes());
        let day = |ms: f64| (ms / 86_400_000.0 + 25_569.0).to_le_bytes();
        let price = |out: &mut Vec<u8>, ms: f64, price: f64| {
            match v {
                31.. => out.extend((price as f32).to_le_bytes()),
                9.. => out.extend(price.to_le_bytes()),
                _ => out.extend([0; 32]),
            }
            out.extend(day(ms));
        };
        text(&mut out, self.name);
        out.extend(v.to_le_bytes());
        if v >= 10 {
            text(&mut out, self.coin);
        }
        count(&mut out, 2);
        out.extend([7; 288]);
        if v >= 3 {
            count(&mut out, self.ticker.len());
            self.ticker.iter().for_each(|&at| price(&mut out, at, 1.0));
        }
        count(&mut out, self.orders);
        out.extend(vec![9; 224 * self.orders]);
        out.extend([0; 16]);
        if v >= 31 {
            out.push(4);
        }
        count(&mut out, self.prints.len());
        for &(ms, price, qty) in &self.prints {
            out.extend(day(ms));
            if v >= 31 {
                out.extend((price as f32).to_le_bytes());
                out.extend((qty as f32).to_le_bytes());
            } else {
                out.extend(price.to_le_bytes());
                out.extend(qty.abs().to_le_bytes());
                out.extend([3, 0, 0, 0, 5, u8::from(qty > 0.0), 1, 0]);
            }
        }
        if v >= 2 {
            text(&mut out, "channel");
        }
        let figures = match v {
            27.. => 184,
            25.. => 176,
            21.. => 159,
            20 => 151,
            17.. => 143,
            16 => 135,
            15 => 133,
            11.. => 125,
            8.. => 117,
            7 => 109,
            6 => 85,
            5 => 41,
            4 => 20,
            _ => 0,
        };
        out.extend(vec![1; figures]);
        if v >= 12 {
            count(&mut out, 1);
            out.extend(vec![2; if v >= 32 { 16 } else { 40 }]);
        }
        if v >= 14 {
            count(&mut out, 1);
            out.extend([2; 16]);
        }
        if v >= 19 {
            text(&mut out, self.market);
        }
        if v >= 22 {
            out.push(1);
            out.extend(2_i32.to_le_bytes());
            out.extend(vec![0; 4600]);
        }
        if v >= 23 {
            for rows in [2, 1] {
                count(&mut out, rows);
                (0..rows).for_each(|_| price(&mut out, NOON as f64, 1.0));
            }
        }
        if v >= 24 {
            count(&mut out, self.buckets);
            for at in 0..self.buckets {
                let mut row = day((NOON - 5_000 * at as i64) as f64).to_vec();
                row.resize(if v >= 31 { 28 } else { 48 }, 0);
                out.extend(row);
            }
        }
        if v >= 26 {
            count(&mut out, 1);
            out.extend([3; 24]);
        }
        if v >= 28 {
            count(&mut out, self.marks);
            (0..self.marks).for_each(|at| price(&mut out, (NOON + at as i64) as f64, 1.0));
        }
        if v >= 29 {
            out.extend([1, 0, 0, 0]);
            count(&mut out, 0);
        }
        if v >= 33 {
            out.extend([0; 8]);
        }
        out
    }
}

fn sheet<'a>(stretch: &'a Stretch, prints: &'a [Tick], marks: &'a [(i64, f32)]) -> Vec<u8> {
    let mut file = Vec::new();
    let sheet = Sheet {
        stretch,
        coin: "BTC",
        quote: "USDT",
        prints,
        marks,
    };
    write(&mut file, &sheet).unwrap();
    file
}

const NOW: i64 = NOON + 24 * HOUR;

#[test]
fn a_written_stretch_reads_back_to_the_bit() {
    let stretch = stretch(NOON - 7, NOON + 20 * MINUTE + 13);
    let prints = market(NOON, NOON + 20 * MINUTE, 61_234.5);
    let read = read(&sheet(&stretch, &prints, &[(NOON, 61_000.0)]), NOW).unwrap();
    assert_eq!(bits(&read.prints), bits(&prints));
    // The quiet before the first print and after the last is covered too.
    assert_eq!(read.covered.spans(), [(stretch.from_ms, stretch.to_ms)]);
    assert_eq!((read.marks, read.left_out), (1, 0));
    assert_eq!((&*read.name, &*read.market), ("USDT-BTC", "BTCUSDT"));
    let tag = read.tag.unwrap();
    assert_eq!((&*tag.exchange, &*tag.coin), ("4:00000000", "BTC"));
}

/// Every millisecond of a day survives being told in days.
#[test]
fn no_millisecond_is_lost_in_a_moment() {
    let ticks: Vec<Tick> = (0..86_400_000_i64)
        .step_by(9_973)
        .map(|at| Tick {
            time_ms: (NOON + at) as f64,
            price: 1.0,
            qty: 1.0,
            side: Side::Buy,
        })
        .collect();
    let stretch = stretch(NOON, NOON + 24 * HOUR);
    let read = read(&sheet(&stretch, &ticks, &[]), NOW).unwrap();
    assert_eq!(bits(&read.prints), bits(&ticks));
}

/// The layout is told version by version; the prints come out the same of every one.
#[test]
fn every_version_of_the_layout_is_read() {
    let prints = market(NOON, NOON + 5 * MINUTE, 50.0);
    let last = NOON + 5 * MINUTE;
    let expected: Vec<Tick> = prints
        .iter()
        .copied()
        .filter(|tick| (tick.time_ms as i64) < last)
        .collect();
    for version in 1..=33 {
        let raw = Raw {
            version,
            orders: 2,
            marks: 3,
            ..Raw::of(&prints, 0)
        };
        let read = read(&raw.bytes(), NOW).unwrap_or_else(|bad| panic!("{version}: {bad}"));
        assert_eq!(bits(&read.prints), bits(&expected), "{version}");
        assert_eq!(read.covered.spans(), [(NOON, last - 1)], "{version}");
        assert!(read.saved && read.tag.is_none(), "{version}");
        assert_eq!(read.market.is_empty(), version < 19, "{version}");
        assert_eq!(read.coin.is_empty(), version < 10, "{version}");
        assert_eq!(read.marks, if version >= 28 { 3 } else { 0 }, "{version}");
    }
    let newer = Raw {
        version: 34,
        ..Raw::of(&prints, 0)
    };
    assert_eq!(
        read(&newer.bytes(), NOW).unwrap_err(),
        BadFile::NewerMoonbot(34)
    );
}

/// The same prints in every version, for the library to read (`moon-backtest`'s bench).
#[test]
#[ignore = "needs MOON_FILES_VERSIONS"]
fn writes_every_version() {
    let folder = std::path::PathBuf::from(std::env::var_os("MOON_FILES_VERSIONS").unwrap());
    let mut prints = market(NOON, NOON + 30 * MINUTE, 100.0);
    // A shot every other minute, for a strategy to trade on.
    for (at, tick) in prints.iter_mut().enumerate() {
        if at % 480 > 470 {
            tick.price *= 0.985;
        }
    }
    for version in 1..=33 {
        let raw = Raw {
            version,
            ..Raw::of(&prints, 0)
        };
        std::fs::write(folder.join(format!("{version}.bin")), raw.bytes()).unwrap();
    }
}

/// Five-second buckets reach hours back, and there are no prints in them.
#[test]
fn folded_buckets_are_no_cover() {
    let prints = market(NOON, NOON + 5 * MINUTE, 50.0);
    let raw = Raw {
        buckets: 3_000,
        ..Raw::of(&prints, 0)
    };
    let read = read(&raw.bytes(), NOW).unwrap();
    assert_eq!(read.covered.spans(), [(NOON, NOON + 5 * MINUTE - 1)]);
}

#[test]
fn a_silence_nobody_vouches_for_splits_the_cover() {
    let (first, second) = (NOON, NOON + 7 * HOUR);
    let mut prints = market(first, first + MINUTE, 50.0);
    prints.extend(market(second, second + MINUTE, 50.0));
    let read_of = |raw: Raw| read(&raw.bytes(), NOW).unwrap().covered;
    // Seven hours without a print.
    let covered = read_of(Raw::of(&prints, 0));
    assert_eq!(
        covered.spans(),
        [(first, first + MINUTE), (second, second + MINUTE - 1)]
    );

    // Five minutes: a quiet market while the ticker went on, a bot that was off when it did not.
    let second = first + 6 * MINUTE;
    let mut prints = market(first, first + MINUTE, 50.0);
    prints.extend(market(second, second + MINUTE, 50.0));
    let every = |step| (first..second + MINUTE).step_by(step).map(|at| at as f64);
    let heard = Raw {
        ticker: every(2_000).collect(),
        ..Raw::of(&prints, 0)
    };
    assert_eq!(
        read_of(heard.clone()).spans(),
        [(first, second + MINUTE - 1)]
    );
    let mut deaf = heard;
    deaf.ticker
        .retain(|&at| at < (first + 2 * MINUTE) as f64 || at > (second - 5_000) as f64);
    assert_eq!(
        read_of(deaf).spans(),
        [(first, first + MINUTE), (second, second + MINUTE - 1)]
    );
}

/// One moment gone wrong must not stretch the cover over years, nor hide that a print is missing.
#[test]
fn an_absurd_moment_does_not_widen_the_cover() {
    let prints = market(NOON, NOON + 5 * MINUTE, 50.0);
    let cover = [(NOON, NOON + 5 * MINUTE - 1)];
    let with = |at: usize, moment: f64| {
        let mut raw = Raw::of(&prints, 0);
        raw.prints[at].0 = moment;
        read(&raw.bytes(), NOW)
    };
    let year = 365.0 * 24.0 * HOUR as f64;
    let first = with(0, NOON as f64 - 3.0 * year).unwrap();
    assert_eq!(
        (first.covered.spans(), first.left_out),
        (&[(NOON + 250, cover[0].1)][..], 2)
    );
    for moment in [
        f64::NAN,
        f64::INFINITY,
        -1.0,
        NOON as f64 - year,
        NOW as f64 + year,
    ] {
        let read = with(600, moment).unwrap();
        let lost = NOON + 600 * 250;
        let around = [(NOON, lost - 250), (lost + 250, cover[0].1)];
        assert_eq!(
            (read.covered.spans(), read.left_out),
            // Its print is missing somewhere between its neighbours.
            (&around[..], 2),
            "{moment}"
        );
    }
    // One ahead of all that follow leaves all of them behind it.
    assert_eq!(
        with(600, (NOON + 20 * HOUR) as f64).unwrap_err(),
        BadFile::Damaged
    );
    // The last one, ahead of the rest.
    let last = with(prints.len() - 1, (NOON + 20 * HOUR) as f64).unwrap();
    assert_eq!(last.covered.spans(), [(NOON, NOON + 5 * MINUTE - 250)]);
}

#[test]
fn broken_rows_are_left_out_or_the_file_is_refused() {
    let prints = market(NOON, NOON + 5 * MINUTE, 50.0);
    let with = |broken: usize, price: f64, qty: f64| {
        let mut raw = Raw::of(&prints, 0);
        raw.prints[100..100 + broken].iter_mut().for_each(|print| {
            (print.1, print.2) = (price, qty);
        });
        read(&raw.bytes(), NOW)
    };
    let broken = [
        (f64::NAN, 1.0),
        (0.0, 1.0),
        (-5.0, 1.0),
        (f64::INFINITY, 1.0),
        (5.0, 0.0),
    ];
    for (price, qty) in broken {
        let read = with(3, price, qty).unwrap();
        // The three, and the prints of the last millisecond.
        assert_eq!(read.left_out, 4);
        assert!(
            read.prints
                .iter()
                .all(|tick| tick.price > 40.0 && tick.qty > 0.0)
        );
        assert_eq!(with(40, price, qty).unwrap_err(), BadFile::Damaged);
    }
}

/// Anyone can write a tag; it does not make a market quiet for years.
#[test]
fn a_stated_stretch_is_believed_for_hours() {
    let prints = market(NOON, NOON + 5 * MINUTE, 50.0);
    let covered = |from_ms, to_ms| {
        let file = sheet(&stretch(from_ms, to_ms), &prints, &[]);
        read(&file, NOW).unwrap().covered.spans().to_vec()
    };
    let (from, to) = (NOON - 5 * HOUR, NOON + 6 * HOUR);
    assert_eq!(covered(from, to), [(from, to)]);
    let years = NOON - 5_000 * 24 * HOUR;
    assert_eq!(
        covered(years, NOON + 20 * HOUR),
        [(NOON, NOON + 5 * MINUTE),]
    );
}

/// Prints come over several connections: a few seconds back is their order and not their time.
#[test]
fn prints_out_of_order_are_put_in_order() {
    let prints = market(NOON, NOON + 5 * MINUTE, 50.0);
    let mut raw = Raw::of(&prints, 0);
    raw.prints.chunks_mut(8).for_each(<[_]>::reverse);
    let read = read(&raw.bytes(), NOW).unwrap();
    assert!(read.prints.is_sorted_by(|a, b| a.time_ms <= b.time_ms));
    assert!(read.prints.len() + 1 >= prints.len());
}

#[test]
fn the_terminals_own_file_is_whole_or_refused() {
    let stretch = stretch(NOON, NOON + MINUTE);
    let prints = market(NOON, NOON + MINUTE, 50.0);
    let file = sheet(&stretch, &prints, &[]);
    for at in (0..file.len()).step_by(41) {
        let mut broken = file.clone();
        broken[at] ^= 0x10;
        assert!(read(&broken, NOW).is_err(), "a flipped bit at {at}");
    }
    let at = file
        .windows(11)
        .rposition(|bytes| bytes == b"\"version\":1")
        .unwrap();
    let mut newer = file.clone();
    newer[at + 10] = b'2';
    assert_eq!(read(&newer, NOW).unwrap_err(), BadFile::NewerTerminal);
}

/// Numbers that look random, the same every time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888);
        (self.0 >> 33) as usize % limit.max(1)
    }
}

/// Whatever the bytes are, the answer is a chart that holds together or a refusal.
#[test]
fn no_bytes_break_the_reader() {
    let prints = market(NOON, NOON + 20_000, 50.0);
    let mut dice = Dice(7);
    let check = |bytes: &[u8]| {
        let Ok(chart) = read(bytes, NOW) else { return };
        assert!(!chart.prints.is_empty());
        assert!(chart.prints.is_sorted_by(|a, b| a.time_ms <= b.time_ms));
        for tick in &chart.prints {
            assert!(tick.price.is_finite() && tick.price > 0.0);
            assert!(tick.qty.is_finite() && tick.qty > 0.0);
            assert!(chart.covered.contains_ms(tick.time_ms as i64));
        }
        // Never more than the silence that may lie between two prints.
        assert!(chart.covered.width_ms() < 24 * HOUR * prints.len() as i64);
    };
    let own = sheet(&stretch(NOON, NOON + 20_000), &prints, &[(NOON, 1.0)]);
    let files = [1, 5, 9, 16, 24, 30, 31, 33].map(|version| {
        Raw {
            version,
            orders: 1,
            buckets: 3,
            marks: 2,
            ticker: vec![NOON as f64; 3],
            ..Raw::of(&prints, 0)
        }
        .bytes()
    });
    for file in files.iter().chain([&own]) {
        for end in 0..file.len() {
            check(&file[..end]);
        }
        for _ in 0..4_000 {
            let mut file = file.clone();
            for _ in 0..=dice.below(4) {
                let at = dice.below(file.len());
                file[at] = match dice.below(3) {
                    0 => file[at] ^ (1 << dice.below(8)),
                    1 => 0xff,
                    _ => dice.below(256) as u8,
                };
            }
            check(&file);
        }
    }
    for len in 0..600 {
        let noise: Vec<u8> = (0..len).map(|_| dice.below(256) as u8).collect();
        check(&noise);
    }
}
