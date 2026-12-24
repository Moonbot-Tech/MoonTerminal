use super::super::bin::read;
use super::super::tests::{Bench, HOUR, MINUTE, NOON, bits, market, on, stretch};
use super::*;
use crate::store::tiles::TileSource;

fn job<'a>(stretches: &'a [Stretch]) -> Save<'a> {
    Save {
        name: "Shots",
        stretches,
        worth: &|_| TickValue::Unknown,
        btc: &|_| None,
    }
}

fn files(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn one_stretch_is_a_bin_named_as_moonbot_would() {
    let bench = Bench::new();
    let tape = market(NOON, NOON + 10 * MINUTE, 100.0);
    bench.tape(&stretch(NOON, NOON + 10 * MINUTE), &tape);
    let part = [stretch(NOON + MINUTE, NOON + 2 * MINUTE)];
    let out = bench.path().join("out");
    let save = || save(&job(&part), To::Folder(&out), &bench.stores, &on).unwrap();
    let first = save();
    assert_eq!(
        (first.written, first.left_out, first.candles),
        (1, vec![], false)
    );
    save();
    assert_eq!(
        files(&out),
        [
            "Demo_BTC 15-11-2026 12-01 (2).bin",
            "Demo_BTC 15-11-2026 12-01.bin"
        ]
    );
    let read = read(&std::fs::read(first.path).unwrap(), i64::MAX / 4).unwrap();
    let inside: Vec<Tick> = (tape.into_iter())
        .filter(|tick| (part[0].from_ms..=part[0].to_ms).contains(&(tick.time_ms as i64)))
        .collect();
    assert_eq!(bits(&read.prints), bits(&inside));
}

/// Two spans side by side are one tape; a missing minute between them is a missing minute.
#[test]
fn a_stretch_without_all_its_prints_is_told_and_not_written() {
    let bench = Bench::new();
    let tape = market(NOON, NOON + 20 * MINUTE, 100.0);
    bench.tape(&stretch(NOON, NOON + 5 * MINUTE), &tape);
    bench.tape(&stretch(NOON + 5 * MINUTE + 1, NOON + 10 * MINUTE), &tape);
    bench.tape(&stretch(NOON + 11 * MINUTE, NOON + 20 * MINUTE), &tape);
    bench.tape(&stretch(NOON + HOUR, NOON + 2 * HOUR), &[]);
    let stretches = [
        stretch(NOON + 9 * MINUTE, NOON + 12 * MINUTE),
        stretch(NOON + 4 * MINUTE, NOON + 6 * MINUTE),
        stretch(NOON + HOUR, NOON + HOUR + MINUTE),
        stretch(NOON + 5 * HOUR, NOON + 6 * HOUR),
    ];
    let lacking = |held_ms, of_ms| Lacking::Tape { held_ms, of_ms };
    let out = bench.path().join("out");
    let saved = save(&job(&stretches), To::Folder(&out), &bench.stores, &on).unwrap();
    let minutes = 2 * MINUTE + 2;
    let left_out = vec![
        (0, lacking(minutes, 3 * MINUTE + 1)),
        (2, Lacking::Quiet),
        (3, lacking(0, HOUR + 1)),
    ];
    assert_eq!((saved.written, saved.left_out), (1, left_out));
    let nothing = save(&job(&stretches[..1]), To::Folder(&out), &bench.stores, &on);
    assert!(matches!(nothing, Err(SaveError::Nothing(left)) if left.len() == 1));
    assert_eq!(files(&out), ["Shots.zip"]);
}

#[test]
fn contracts_need_a_size() {
    let bench = Bench::new();
    let gate = Stretch {
        exchange: "9:00000000".into(),
        market: "ACE_USDT".into(),
        ..stretch(NOON, NOON + MINUTE)
    };
    let mut tape = market(NOON, NOON + MINUTE, 100.0);
    tape.iter_mut().for_each(|tick| tick.qty = 3.0);
    bench.tape_from(&gate, &tape, TileSource::Venue);
    let stretches = [gate];
    let refused = save(
        &job(&stretches),
        To::Folder(bench.path()),
        &bench.stores,
        &on,
    );
    let Err(SaveError::Nothing(left_out)) = refused else {
        panic!("written without a size");
    };
    assert_eq!(left_out, [(0, Lacking::ContractSize)]);
    let sized = Save {
        worth: &|_| TickValue::LinearContracts {
            coins_per_contract: 0.1,
            step: 0.1,
        },
        ..job(&stretches)
    };
    let saved = save(&sized, To::Folder(bench.path()), &bench.stores, &on).unwrap();
    let read = read(&std::fs::read(saved.path).unwrap(), i64::MAX / 4).unwrap();
    assert!(read.prints.iter().all(|tick| tick.qty == 0.3));
}

/// Stopped or refused, nothing half done is left, and a chosen file is replaced only by a whole one.
#[test]
fn nothing_half_done_is_left() {
    let bench = Bench::new();
    let tape = market(NOON, NOON + 10 * MINUTE, 100.0);
    bench.tape(&stretch(NOON, NOON + 10 * MINUTE), &tape);
    let stretches = [
        stretch(NOON, NOON + MINUTE),
        stretch(NOON + MINUTE, NOON + 2 * MINUTE),
    ];
    let out = bench.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let chosen = out.join("mine.zip");
    std::fs::write(&chosen, "old").unwrap();
    let to = To::File(&chosen);
    let stopped = save(&job(&stretches), to, &bench.stores, &|step| step.done < 1);
    assert!(matches!(stopped, Err(SaveError::Stopped)));
    assert_eq!(files(&out), ["mine.zip"]);
    assert_eq!(std::fs::read(&chosen).unwrap(), b"old");
    let saved = save(&job(&stretches), to, &bench.stores, &on).unwrap();
    assert_eq!(saved.bytes, std::fs::metadata(&chosen).unwrap().len());
    assert_eq!(files(&out), ["mine.zip"]);
}

#[test]
fn the_mark_begins_with_the_stretch() {
    use crate::price::{PriceSample, QuoteStore};
    let bench = Bench::new();
    let path = bench.stores.prices.clone().unwrap();
    let sample = |t_ms, mark| PriceSample {
        t_ms,
        bid: 1.0,
        ask: 2.0,
        mark,
        funding: None,
    };
    let samples = [
        sample(NOON, 5.0),
        sample(NOON + 10, 5.0),
        sample(NOON + 20, 6.5),
    ];
    let mut quotes = QuoteStore::open(&path).unwrap();
    quotes
        .write(super::super::tests::EXCHANGE, "BTCUSDT", &samples)
        .unwrap();
    let marks = marks(&stretch(NOON, NOON + MINUTE), &bench.stores);
    assert_eq!(marks, [(NOON, 5.0), (NOON + 20, 6.5)]);
}
