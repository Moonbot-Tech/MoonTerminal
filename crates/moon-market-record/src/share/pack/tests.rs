use std::io::Cursor;

use super::super::bin::tests::Raw;
use super::super::look::Item;
use super::super::tests::{
    Bench, EXCHANGE, HOUR, MARKET, MINUTE, NOON, hints, market, on, stretch,
};
use super::super::{Save, To, look, save};
use super::*;
use crate::fetch::venue_caps::TickValue;

/// An archive somebody else made.
fn zipped(folder: &Path, entries: &[(&str, &[u8])]) -> std::path::PathBuf {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    let path = folder.join("given.zip");
    std::fs::write(&path, zip.finish().unwrap().into_inner()).unwrap();
    path
}

fn looked(bench: &Bench, path: std::path::PathBuf) -> Vec<Item> {
    look(&[path], &hints(&[], &|_| 0), &bench.stores, &on)
        .unwrap()
        .items
}

/// A bad entry does not stop the others, and no name in an archive is ever a path.
#[test]
fn a_zip_of_bare_files_is_read() {
    let bench = Bench::new();
    let raw = Raw::of(&market(NOON, NOON + MINUTE, 100.0), 0).bytes();
    let path = zipped(
        bench.path(),
        &[
            ("..\\..\\evil/../a.bin", &raw),
            ("notes.txt", b"hello"),
            ("broken.BIN", &raw[..raw.len() / 2]),
            ("b.bin", &raw),
        ],
    );
    let items = looked(&bench, path);
    let told: Vec<(&str, bool)> = items
        .iter()
        .map(|item| (&*item.name, item.found.is_ok()))
        .collect();
    assert_eq!(
        told,
        [("a.bin", true), ("broken.BIN", false), ("b.bin", true)]
    );
    assert_eq!(*items[1].found.as_ref().unwrap_err(), BadFile::CutShort);
}

#[test]
fn a_bomb_is_not_unpacked() {
    let bench = Bench::new();
    let path = zipped(bench.path(), &[("a.bin", &vec![0; 64 * 1024 * 1024])]);
    assert!(std::fs::metadata(&path).unwrap().len() < 128 * 1024);
    let items = looked(&bench, path);
    assert_eq!(*items[0].found.as_ref().unwrap_err(), BadFile::TooLarge);
}

/// Entries that name the same bytes, or more of them than there are, unpack without an end.
#[test]
fn entries_that_share_their_bytes_are_a_bomb() {
    let bench = Bench::new();
    let raw = Raw::of(&market(NOON, NOON + MINUTE, 100.0), 0).bytes();
    let whole = std::fs::read(zipped(bench.path(), &[("a.bin", &raw)])).unwrap();
    let end = whole.len() - 22;
    let start = u32::from_le_bytes(whole[end + 16..end + 20].try_into().unwrap()) as usize;
    let entry = whole[start..end].to_vec();
    let mut shared = whole[..start].to_vec();
    for at in 0..50 {
        let mut entry = entry.clone();
        entry[46] = b'A' + at;
        shared.extend(entry);
    }
    let mut record = whole[end..].to_vec();
    record[8..10].copy_from_slice(&50_u16.to_le_bytes());
    record[10..12].copy_from_slice(&50_u16.to_le_bytes());
    record[12..16].copy_from_slice(&(50 * entry.len() as u32).to_le_bytes());
    shared.extend(record);
    let path = bench.path().join("shared.zip");
    std::fs::write(&path, shared).unwrap();
    let items = looked(&bench, path);
    assert_eq!(items.len(), 1);
    assert_eq!(*items[0].found.as_ref().unwrap_err(), BadFile::TooLarge);
}

#[test]
fn an_archive_of_too_many_or_of_none_is_refused() {
    let bench = Bench::new();
    let refused = |path| looked(&bench, path)[0].found.as_ref().unwrap_err().clone();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for at in 0..=MOST_FILES * 2 {
        zip.start_file(format!("{at}"), stored).unwrap();
    }
    let path = bench.path().join("many.zip");
    std::fs::write(&path, zip.finish().unwrap().into_inner()).unwrap();
    assert_eq!(refused(path), BadFile::TooLarge);
    assert_eq!(
        refused(zipped(bench.path(), &[("a.txt", b"")])),
        BadFile::NoPrints
    );
    // The large form of the directory, of which only the pointer to it is there.
    let mut large = std::fs::read(zipped(bench.path(), &[("a.bin", b"1")])).unwrap();
    large.splice(large.len() - 22..large.len() - 22, *b"PK\x06\x07");
    let path = bench.path().join("large.zip");
    std::fs::write(&path, large).unwrap();
    assert_eq!(refused(path), BadFile::TooLarge);
}

#[test]
fn a_description_from_a_newer_terminal_is_said_so() {
    let bench = Bench::new();
    let raw = Raw::of(&market(NOON, NOON + MINUTE, 100.0), 0).bytes();
    let described = |json: &[u8]| {
        let path = zipped(bench.path(), &[("a.bin", &raw), (DESCRIPTION, json)]);
        looked(&bench, path)[0]
            .found
            .as_ref()
            .map(|_| ())
            .map_err(Clone::clone)
    };
    assert_eq!(described(br#"{"version":2}"#), Err(BadFile::NewerTerminal));
    assert_eq!(described(b"{"), Err(BadFile::Damaged));
    assert_eq!(
        described(br#"{"version":1,"format":"x"}"#),
        Err(BadFile::Damaged)
    );
    let whole = br#"{"version":1,"format":"moonterminal-tapes","clock":"UTC","files":[]}"#;
    assert_eq!(described(whole), Ok(()));
}

/// Whatever is wrong with an archive's bytes, the answer is a refusal.
#[test]
fn no_bytes_break_an_archive() {
    let bench = Bench::new();
    let raw = Raw::of(&market(NOON, NOON + 5_000, 100.0), 0).bytes();
    let json = br#"{"version":1,"format":"moonterminal-tapes","clock":"UTC","files":[],
        "candles":[{"file":"c.csv","exchange":"4:00000000"}]}"#;
    let rows = b"market,kind\nBTCUSDT,5,1794744000000,1,2,1,2,3,4\n";
    let entries: [(&str, &[u8]); 3] = [("a.bin", &raw), (DESCRIPTION, json), ("c.csv", rows)];
    let whole = std::fs::read(zipped(bench.path(), &entries)).unwrap();
    let path = bench.path().join("broken.zip");
    let mut state = 11_u32;
    let mut dice = |below: usize| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (state >> 8) as usize % below
    };
    for turn in 0..1_500 {
        let mut broken = whole.clone();
        if turn % 3 == 0 {
            broken.truncate(dice(whole.len()));
        } else {
            for _ in 0..=turn % 4 {
                let at = dice(broken.len());
                broken[at] = dice(256) as u8;
            }
        }
        std::fs::write(&path, &broken).unwrap();
        let Ok(mut given) = Given::open(&path) else {
            continue;
        };
        for at in 0..given.len() {
            given.chart_name(at);
            let _ = given
                .chart(at)
                .map(|(bytes, _)| super::super::bin::read(&bytes, i64::MAX / 4));
        }
        given.candles(EXCHANGE, i64::MAX / 4);
    }
}

/// The candles of an archive are those a run over its tapes reads, each once, by the kind they were.
#[test]
fn an_archive_carries_the_candles_around_its_tapes() {
    let bench = Bench::new();
    let tape = market(NOON - 30 * HOUR, NOON + HOUR, 100.0);
    let btc = market(NOON - 30 * HOUR, NOON + HOUR, 60_000.0);
    let (first, second) = (
        stretch(NOON + 90_000, NOON + 6 * MINUTE),
        stretch(NOON + 7 * MINUTE, NOON + 9 * MINUTE),
    );
    let eth = |stretch: &Stretch| Stretch {
        market: "ETHUSDT".into(),
        ..stretch.clone()
    };
    let stretches = [eth(&first), eth(&second)];
    stretches
        .iter()
        .for_each(|stretch| bench.tape(stretch, &tape));
    // Five minutes of the exchange's until ten and the core's ring all along; BTC's minutes, one of
    // a bucket missing.
    let until = |to: i64| {
        let end = tape.partition_point(|tick| (tick.time_ms as i64) < to);
        &tape[..end]
    };
    let split = NOON - 2 * HOUR;
    bench.candles(EXCHANGE, "ETHUSDT", 5, until(split));
    bench.candles(EXCHANGE, "ETHUSDT", RING_5M_KIND, &tape);
    let mut minutes = Vec::new();
    crate::candles::aggregate_trades(&btc, MINUTE_MS, &mut minutes);
    minutes.retain(|row| row.t_open_ms as i64 != NOON - HOUR + MINUTE);
    bench.rows(EXCHANGE, MARKET, 1, minutes.clone());
    let job = Save {
        name: "Shots",
        stretches: &stretches,
        worth: &|_| TickValue::Base,
        btc: &|_| Some(MARKET.into()),
    };
    let saved = save(
        &job,
        To::Folder(&bench.path().join("out")),
        &bench.stores,
        &on,
    )
    .unwrap();
    assert!(saved.candles);

    let mut given = Given::open(&saved.path).unwrap();
    assert_eq!((given.len(), given.name()), (2, Some("Shots")));
    assert_eq!(
        [0, 1].map(|at| given.chart_name(at).unwrap()),
        [
            "Demo_ETH 15-11-2026 12-01.bin",
            "Demo_ETH 15-11-2026 12-07.bin"
        ]
    );
    assert!(given.has_candles(EXCHANGE) && !given.has_candles("2:00000000"));
    let candles = given.candles(EXCHANGE, i64::MAX / 4).unwrap();
    let of = |market: &str, kind| {
        let mut all = candles.of(&stretches[0]).into_iter();
        let rows = all.find(|(m, k, _)| m == market && *k == kind);
        rows.map(|(.., rows)| rows).unwrap_or_default()
    };
    let opens = |rows: &[ChartCandle]| {
        let first = rows.first().map(|row| row.t_open_ms as i64);
        (
            first,
            rows.last().map(|row| row.t_open_ms as i64),
            rows.len(),
        )
    };
    let (five, before) = (CANDLE_MS, NOON - LOOKBACK_MS);
    let count =
        |from: i64, to: i64, span: i64| (Some(from), Some(to), ((to - from) / span + 1) as usize);
    assert_eq!(opens(&of("ETHUSDT", 5)), count(before, split - five, five));
    assert_eq!(
        opens(&of("ETHUSDT", RING_5M_KIND)),
        count(before, NOON - five, five)
    );
    let minute = of(MARKET, 1);
    assert_eq!(opens(&minute), count(NOON, NOON + 6 * MINUTE, MINUTE_MS));
    // To the bit, through the text.
    let told = minutes
        .iter()
        .filter(|row| (NOON..=NOON + 6 * MINUTE).contains(&(row.t_open_ms as i64)));
    assert!(minute.iter().eq(told));
    // Folded from whole buckets of minutes only.
    let fives = of(MARKET, 5);
    assert_eq!(opens(&fives).0, Some(before));
    assert!(fives.iter().all(|row| row.t_open_ms as i64 != NOON - HOUR));
    assert_eq!(
        fives.len(),
        ((NOON + five - before) / five + 1 - 1) as usize
    );
}
