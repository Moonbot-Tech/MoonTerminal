use super::*;
use crate::fetch::bulk::tests::{Fake, at, gz, line, venue, zip};
use crate::fetch::bulk::{Bulk, Event};
use crate::venue::{Brand, MarketKind};

const DAY: i64 = 86_400_000;

fn start() -> i64 {
    at("2026-11-01T00:00:00Z")
}

/// A file of Binance's with trades of these numbers and moments after the first day's midnight.
fn agg(trades: &[(u64, i64)]) -> String {
    let row = |(id, ms): &(u64, i64)| format!("{id},1.5,2.0,1,1,{},false\n", start() + ms);
    trades.iter().map(row).collect()
}

/// Read day files one after another. The trades come back by their time, and what is not trades
/// between them, all after the first midnight.
fn read_days(
    venue: crate::venue::Venue,
    market: &str,
    files: Vec<Option<Vec<u8>>>,
    cut: (i64, i64),
) -> Vec<String> {
    let mut fake = Fake::default();
    let mut pieces = Vec::new();
    for (n, file) in files.into_iter().enumerate() {
        let url = format!("https://archive.test/{n}");
        let (from_ms, to_ms) = (start() + n as i64 * DAY, start() + (n as i64 + 1) * DAY - 1);
        pieces.push(Piece {
            from_ms: from_ms.max(start() + cut.0),
            to_ms: to_ms.min(start() + cut.1),
            source: Source::File(File {
                url: url.clone(),
                from_ms,
                to_ms,
                bytes: None,
            }),
        });
        if let Some(file) = file {
            fake.files.insert(url, file);
        }
    }
    let plan = Plan {
        venue,
        market: market.into(),
        pieces,
    };
    let (bulk, temp) = (Bulk { line: line(fake).0 }, tempfile::tempdir().unwrap());
    let (stop, mut told) = (AtomicBool::new(false), Vec::new());
    let ms = |ms: i64| ms - start();
    bulk.read(
        &plan,
        temp.path(),
        &Default::default(),
        &stop,
        &mut |event| {
            told.push(match event {
                Event::Prints { ticks, through_ms } => {
                    let times: Vec<i64> =
                        ticks.iter().map(|tick| ms(tick.time_ms as i64)).collect();
                    format!("{times:?} to {}", ms(through_ms))
                }
                Event::Gap(Gap {
                    from_ms,
                    to_ms,
                    cause,
                }) => {
                    let cause = format!("{cause:?}");
                    let name = cause.split(['(', ' ']).next().unwrap();
                    format!("{name} {}..{}", ms(from_ms), ms(to_ms))
                }
            });
            ControlFlow::Continue(())
        },
    )
    .unwrap();
    told
}

fn binance(files: Vec<Option<String>>, cut: (i64, i64)) -> Vec<String> {
    let files = files.into_iter().map(|file| file.map(|text| zip(&text)));
    let venue = venue(Brand::Binance, MarketKind::Futures);
    read_days(venue, "SYNUSDT", files.collect(), cut)
}

const ALL: (i64, i64) = (0, i64::MAX / 4);

/// Numbers that go on prove the quiet between them, over midnight as well. Whether the last file is
/// whole nothing can tell, and it is taken at its word.
#[test]
fn files_join_where_the_numbers_go_on() {
    let days = [agg(&[(7, 5), (8, 9_000)]), agg(&[(9, DAY + 60_000)])];
    assert_eq!(
        binance(days.map(Some).to_vec(), ALL),
        [
            "[5, 9000] to 9000".to_owned(),
            format!("[{0}] to {0}", DAY + 60_000),
            format!("[] to {}", 2 * DAY - 1),
        ]
    );
}

/// Trades missing inside a file and at its end, where only the next file tells of it. A number left
/// out between neighbours of a moment is nothing.
#[test]
fn missing_trades_are_a_gap_at_their_place() {
    let days = [
        agg(&[(7, 5), (9, 900), (12, 8_000), (13, 9_000)]),
        agg(&[(20, DAY + 60_000)]),
    ];
    assert_eq!(
        binance(days.map(Some).to_vec(), ALL),
        [
            "[5, 900] to 900".to_owned(),
            "Missing 901..7999".into(),
            "[8000, 9000] to 9000".into(),
            format!("Missing 9001..{}", DAY + 59_999),
            format!("[{0}] to {0}", DAY + 60_000),
            format!("[] to {}", 2 * DAY - 1),
        ]
    );
}

/// The wanted time cuts trades and holes alike.
#[test]
fn nothing_outside_the_wanted_time_comes_out() {
    let day = agg(&[(7, 5), (12, 8_000), (13, 9_000), (14, 9_500), (30, 20_000)]);
    assert_eq!(
        binance(vec![Some(day)], (7_000, 15_000)),
        [
            "Missing 7000..7999",
            "[8000, 9000, 9500] to 9500",
            "Missing 9501..15000",
        ]
    );
}

/// A day that is gone and a day that is damaged do not stop the others. The damaged one is known by
/// its checksum, after its trades have been handed over: its gap takes them back.
#[test]
fn a_lost_file_is_a_gap_and_the_reading_goes_on() {
    let day = |n: i64| zip(&agg(&[(n as u64 * 100, n * DAY + 5)]));
    let mut broken = day(2);
    let entry = broken.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    broken[entry + 16] ^= 1;
    let files = vec![Some(day(0)), None, Some(broken), Some(day(3))];
    let told = read_days(
        venue(Brand::Binance, MarketKind::Futures),
        "SYNUSDT",
        files,
        ALL,
    );
    assert_eq!(
        told,
        [
            "[5] to 5".to_owned(),
            // From the last trade on: nobody can say any more whether that day was whole.
            format!("NoFile 6..{}", 2 * DAY - 1),
            format!("Damaged {}..{}", 2 * DAY, 3 * DAY - 1),
            format!("[{0}] to {0}", 3 * DAY + 5),
            format!("[] to {}", 4 * DAY - 1),
        ]
    );
}

/// A backwards file, with a hole, after one that runs forwards.
#[test]
fn a_backwards_file_joins_as_well() {
    let row = |id: u64, ms: i64| {
        let ms = start() + ms;
        format!("{}.{:03}000,{id},1.5,-2\n", ms / 1_000, ms % 1_000)
    };
    let first = [row(7, 5), row(8, 9_000)].concat();
    let second = [
        row(12, DAY + 90_000),
        row(10, DAY + 50_000),
        row(9, DAY + 40_000),
    ]
    .concat();
    let files = vec![Some(gz(&first)), Some(gz(&second))];
    let told = read_days(
        venue(Brand::Gate, MarketKind::Futures),
        "SYN_USDT",
        files,
        ALL,
    );
    assert_eq!(
        told,
        [
            "[5, 9000] to 9000".to_owned(),
            format!("[{}, {1}] to {1}", DAY + 40_000, DAY + 50_000),
            format!("Missing {}..{}", DAY + 50_001, DAY + 89_999),
            format!("[{0}] to {0}", DAY + 90_000),
            format!("[] to {}", 2 * DAY - 1),
        ]
    );
}

/// Stamps that count something else would all fall out of the day and leave it empty: a quiet day
/// is not what a file of another unit is.
#[test]
fn a_file_of_other_stamps_is_damaged() {
    let day = format!("7,1.5,2.0,1,1,{},false\n", start() / 1_000);
    assert_eq!(
        binance(vec![Some(day)], ALL),
        [format!("Damaged 0..{}", DAY - 1)]
    );
}

/// The caller may stop at any event.
#[test]
fn a_break_ends_the_reading() {
    let bulk = Bulk {
        line: line(Fake::default()).0,
    };
    let none = |from_ms| Piece {
        from_ms,
        to_ms: from_ms,
        source: Source::None(Cause::NoFile),
    };
    let plan = Plan {
        venue: venue(Brand::Binance, MarketKind::Spot),
        market: "SYNUSDT".into(),
        pieces: vec![none(0), none(1)],
    };
    let (stop, mut events) = (AtomicBool::new(false), 0);
    let read = bulk.read(
        &plan,
        Path::new("unused"),
        &Default::default(),
        &stop,
        &mut |_| {
            events += 1;
            ControlFlow::Break(())
        },
    );
    assert_eq!((read, events), (Err(BulkError::Stopped), 1));
}

/// What the damaged file was to prove of the one before stays unproved.
#[test]
fn a_damaged_file_leaves_the_end_before_it_open() {
    let mut broken = zip(&agg(&[(60, DAY + 5)]));
    let entry = broken.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    broken[entry + 16] ^= 1;
    let files = vec![Some(zip(&agg(&[(7, 5)]))), Some(broken)];
    let told = read_days(
        venue(Brand::Binance, MarketKind::Futures),
        "SYNUSDT",
        files,
        ALL,
    );
    let want = ["[5] to 5".to_owned(), format!("Damaged 6..{}", 2 * DAY - 1)];
    assert_eq!(told, want);
}

/// A stopped second file has emitted rows, but only the first file passed its checksum.
#[test]
fn chart_reuses_validated_files_and_keeps_a_prefix_on_stop() {
    let root = tempfile::tempdir().unwrap();
    let _lifetime = crate::fetch::archive::ChartFiles::start(root.path().to_owned()).unwrap();
    let mut fake = Fake::default();
    let mut pieces = Vec::new();
    for n in 0..2 {
        let url = format!("https://archive.test/{n}");
        let from_ms = start() + n * DAY;
        let to_ms = from_ms + DAY - 1;
        fake.files
            .insert(url.clone(), zip(&agg(&[(n as u64 + 1, n * DAY + 5)])));
        pieces.push(Piece {
            from_ms,
            to_ms,
            source: Source::File(File {
                url,
                from_ms,
                to_ms,
                bytes: None,
            }),
        });
    }
    let plan = Plan {
        venue: venue(Brand::Binance, MarketKind::Futures),
        market: "XALPHAUSDT".into(),
        pieces,
    };
    let (line, fake) = line(fake);
    let reader = Bulk { line };
    let stop = AtomicBool::new(false);
    let result = reader.read_chart(&plan, root.path(), u64::MAX, &stop, &mut |event| {
        if matches!(event, Event::Prints{ ticks, .. } if ticks.iter().any(|t| t.time_ms as i64 >= start() + DAY)) {
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    });
    let Err((BulkError::Stopped, Some(through))) = result else {
        panic!("no validated prefix: {result:?}")
    };
    assert!((start() + 5..start() + DAY).contains(&through));
    for _ in 0..2 {
        let mut rows = 0;
        reader
            .read_chart(&plan, root.path(), u64::MAX, &stop, &mut |event| {
                if let Event::Prints { ticks, .. } = event {
                    rows += ticks.len();
                }
                ControlFlow::Continue(())
            })
            .unwrap();
        assert_eq!(rows, 2);
    }
    let asked = fake.asked.lock().unwrap();
    assert_eq!(
        asked.iter().filter(|(url, _)| url.ends_with("/0")).count(),
        1
    );
    assert_eq!(
        asked.iter().filter(|(url, _)| url.ends_with("/1")).count(),
        2
    );
}

/// Trades of another day in the middle of a file, as one of Gate's has them: put back at their
/// place, and no hole where they stood or where they were missed.
#[test]
fn trades_out_of_their_place_make_no_hole() {
    let row = |id: u64| {
        let ms = start() + id as i64 * 60_000;
        format!("{}.{:03}000,{id},1.5,-2\n", ms / 1_000, ms % 1_000)
    };
    let ids = (30..40).rev().chain((10..15).rev());
    let ids = ids.chain((15..30).rev()).chain((1..10).rev());
    let file = gz(&ids.map(row).collect::<String>());
    let gate = venue(Brand::Gate, MarketKind::Futures);
    let told = read_days(gate, "SYN_USDT", vec![Some(file)], ALL);
    let times: Vec<i64> = (1..40).map(|id| id * 60_000).collect();
    let last = 39 * 60_000;
    let want = [format!("{times:?} to {last}"), format!("[] to {}", DAY - 1)];
    assert_eq!(told, want);
}
