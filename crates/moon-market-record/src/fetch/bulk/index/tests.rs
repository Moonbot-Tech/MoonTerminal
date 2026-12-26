use super::*;
use crate::fetch::bulk::tests::{Fake, Trouble, line};
use crate::fetch::bulk::web::Ask;

fn list(names: &[(&str, u64)], more: bool) -> Vec<u8> {
    let entry = |(name, size): &(&str, u64)| {
        format!("<Contents><Key>{name}</Key><ETag>x</ETag><Size>{size}</Size></Contents>")
    };
    let entries: String = names.iter().map(entry).collect();
    format!("<ListBucketResult><IsTruncated>{more}</IsTruncated>{entries}</ListBucketResult>")
        .into_bytes()
}

/// The bucket answers a thousand names at a time; a coin's own name may not fit an address.
#[test]
fn a_bucket_is_read_to_the_last_name_wanted() {
    let folder = "data/spot/daily/aggTrades/%E5%B8%81USDT/";
    let file = |day: &str| {
        format!("https://data.binance.vision/{folder}%E5%B8%81USDT-aggTrades-{day}.zip")
    };
    let key = |day: &str| format!("data/spot/daily/aggTrades/币USDT/币USDT-aggTrades-{day}.zip");
    let first = format!("{BUCKET_LIST}{folder}&marker={folder}%E5%B8%81USDT-aggTrades-2026-11-01");
    let second = format!(
        "{BUCKET_LIST}{folder}&marker={folder}%E5%B8%81USDT-aggTrades-2026-11-01.zip.CHECKSUM"
    );
    let sum = format!("{}.CHECKSUM", key("2026-11-01"));
    let one = list(&[(&key("2026-11-01"), 11), (&sum, 1)], true);
    let two = list(&[(&key("2026-11-03"), 33), (&key("2026-11-04"), 44)], true);
    let (line, _) = line(Fake {
        files: [(first, one), (second, two)].into(),
        ..Fake::default()
    });
    let stop = AtomicBool::new(false);
    let mut index = Index::new(&line, BulkRoute::BinanceSpot, "币USDT", &stop);
    let urls = ["2026-11-01", "2026-11-02", "2026-11-03"].map(file);
    let held = |bytes| Some(Held { bytes: Some(bytes) });
    assert_eq!(index.find(&urls), Ok(vec![held(11), None, held(33)]));
}

/// Bybit's page is asked for once, and sizes of many files are taken from a few spread over them.
#[test]
fn a_page_of_names_is_read_once_and_weighed_by_a_sample() {
    let folder = "https://public.bybit.com/trading/SYNUSDT/";
    let name = |day: usize| format!("SYNUSDT2026-10-{day:02}.csv.gz");
    let page: String = (1..=30)
        .map(|day| format!("<a href=\"{0}\">{0}</a>", name(day)))
        .collect();
    let files = (1..=30).map(|day| (format!("{folder}{}", name(day)), vec![0; day]));
    let page = [(folder.to_owned(), page.into_bytes())];
    let (line, fake) = line(Fake {
        files: files.chain(page).collect(),
        ..Fake::default()
    });
    let stop = AtomicBool::new(false);
    let mut index = Index::new(&line, BulkRoute::BybitTrading, "SYNUSDT", &stop);
    let url = |day| format!("{folder}{}", name(day));
    assert_eq!(
        index.find(&[url(30), url(31)]),
        Ok(vec![Some(Held { bytes: None }), None])
    );
    let urls: Vec<String> = (1..=30).map(url).collect();
    assert!(index.find(&urls).unwrap().iter().all(Option::is_some));
    let mut files: Vec<File> = (urls.into_iter())
        .map(|url| File {
            url,
            from_ms: 0,
            to_ms: 0,
            bytes: None,
        })
        .collect();
    index
        .weigh(&mut files.iter_mut().collect::<Vec<_>>())
        .unwrap();
    let sizes: Vec<u64> = files.iter().filter_map(|file| file.bytes).collect();
    assert_eq!(sizes, [2, 6, 10, 14, 17, 21, 25, 29]);
    let asked = fake.asked.lock().unwrap();
    assert_eq!(
        asked.iter().filter(|(_, ask)| *ask == Ask::Whole).count(),
        1
    );
}

/// An error page is no list: taken for one, every file of the period would seem never made.
#[test]
fn a_page_that_is_no_list_is_not_an_empty_one() {
    let stop = AtomicBool::new(false);
    let html = b"<html><a href=\"/login\">Sign in</a></html>".to_vec();
    let day = "https://public.bybit.com/trading/SYNUSDT/SYNUSDT2026-10-01.csv.gz".to_owned();
    let folder = "https://public.bybit.com/trading/SYNUSDT/".to_owned();
    let (bybit, _) = line(Fake {
        files: [(folder, html.clone())].into(),
        ..Fake::default()
    });
    let mut index = Index::new(&bybit, BulkRoute::BybitTrading, "SYNUSDT", &stop);
    assert!(matches!(
        index.find(std::slice::from_ref(&day)),
        Err(Halt::Damaged(_))
    ));
    let (never, _) = line(Fake::default());
    let mut index = Index::new(&never, BulkRoute::BybitTrading, "SYNUSDT", &stop);
    assert_eq!(index.find(&[day]), Ok(vec![None]));
    let url = "https://data.binance.vision/data/spot/daily/aggTrades/A/A-aggTrades-2026-11-01.zip";
    let mut index = Index::new(&never, BulkRoute::BinanceSpot, "A", &stop);
    assert!(matches!(
        index.find(&[url.to_owned()]),
        Err(Halt::Damaged(_))
    ));
}

/// A long row of days is known by its ends, wherever they are, and by few questions.
#[test]
fn a_long_row_of_days_is_known_by_its_ends() {
    let url = |day: usize| format!("https://static.okx.com/daily/{day}");
    let urls: Vec<String> = (1..=20).map(url).collect();
    let find = |days: std::ops::RangeInclusive<usize>| {
        let (line, fake) = line(Fake {
            files: days.map(|day| (url(day), vec![0; day])).collect(),
            ..Fake::default()
        });
        let stop = AtomicBool::new(false);
        let found = Index::new(&line, BulkRoute::OkxSwap, "A", &stop).find(&urls);
        let held = found.unwrap().into_iter().zip(1..);
        let held: Vec<usize> = held.filter_map(|(held, day)| held.map(|_| day)).collect();
        let asked = fake.asked.lock().unwrap().len();
        assert!(asked <= 9, "{asked}");
        held
    };
    for (from, to) in [
        (1, 20),
        (1, 18),
        (2, 20),
        (15, 19),
        (18, 18),
        (1, 1),
        (1, 17),
    ] {
        let want: Vec<usize> = (from..=to).collect();
        assert_eq!(find(from..=to), want, "{from}..={to}");
    }
    #[allow(clippy::reversed_empty_ranges)] // no day at all
    let never = find(1..=0);
    assert!(never.is_empty());
}

/// The sizes are for show: a file that does not tell its own costs the plan nothing.
#[test]
fn a_size_that_is_refused_is_left_out() {
    let (line, _) = line(Fake {
        files: [("https://public.bybit.com/b".to_owned(), vec![0; 5])].into(),
        troubles: vec![Trouble::Status(403, None)].into(),
        ..Fake::default()
    });
    let stop = AtomicBool::new(false);
    let mut files = ["a", "b"].map(|name| File {
        url: format!("https://public.bybit.com/{name}"),
        from_ms: 0,
        to_ms: 0,
        bytes: None,
    });
    let index = Index::new(&line, BulkRoute::BybitTrading, "A", &stop);
    index
        .weigh(&mut files.iter_mut().collect::<Vec<_>>())
        .unwrap();
    assert_eq!(files.map(|file| file.bytes), [None, Some(5)]);
}
