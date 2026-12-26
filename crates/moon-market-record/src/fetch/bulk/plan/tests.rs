use super::*;
use crate::fetch::bulk::tests::{Fake, Trouble, at, line, venue};
use crate::venue::{Brand, MarketKind};

/// Plan with an archive that has these files, and check that the pieces cover the time exactly.
fn planned(venue: Venue, market: &str, from: &str, to: &str, now: &str, fake: Fake) -> Vec<String> {
    let (line, stop) = (line(fake).0, AtomicBool::new(false));
    let (from, to) = (at(from), at(to) - 1);
    let plan = plan(&line, venue, market, (from, to), at(now), &stop).unwrap();
    let mut next = from;
    for piece in &plan.pieces {
        assert_eq!(piece.from_ms, next, "{:?}", plan.pieces);
        next = piece.to_ms + 1;
    }
    assert_eq!(next, to + 1);
    let clock = |ms| jiff::Timestamp::from_millisecond(ms).unwrap().to_string();
    let told = |piece: &Piece| {
        let what = match &piece.source {
            Source::File(file) => {
                assert!(file.from_ms <= piece.from_ms && piece.to_ms <= file.to_ms);
                file.url.rsplit('/').next().unwrap().to_owned()
            }
            other => format!("{other:?}"),
        };
        format!("{} {what}", clock(piece.from_ms))
    };
    plan.pieces.iter().map(told).collect()
}

fn having(urls: impl IntoIterator<Item = String>) -> Fake {
    Fake {
        files: urls.into_iter().map(|url| (url, vec![0; 9])).collect(),
        ..Fake::default()
    }
}

fn okx_day(day: &str) -> String {
    let packed = day.replace('-', "");
    format!(
        "https://static.okx.com/cdn/okex/traderecords/trades/daily/{packed}/SYN-USDT-SWAP-trades-{day}.zip"
    )
}

const OKX_OCTOBER: &str = "https://static.okx.com/cdn/okex/traderecords/trades/monthly/202610/SYN-USDT-SWAP-trades-2026-10.zip";

/// A month in one file, days around it, the exchange itself for what is newer. Its days begin at
/// 16:00 UTC, so a UTC month reaches into the next one's first day.
#[test]
fn a_whole_month_is_one_file() {
    let okx = venue(Brand::Okx, MarketKind::Futures);
    let days = ["2026-09-30", "2026-11-01", "2026-11-02"].map(okx_day);
    let files = having(days.into_iter().chain([OKX_OCTOBER.to_owned()]));
    let told = planned(
        okx,
        "SYN-USDT-SWAP",
        "2026-09-30T00:00:00Z",
        "2026-11-03T00:00:00Z",
        "2026-11-02T20:00:00Z",
        files,
    );
    assert_eq!(
        told,
        [
            "2026-09-30T00:00:00Z SYN-USDT-SWAP-trades-2026-09-30.zip",
            "2026-09-30T16:00:00Z SYN-USDT-SWAP-trades-2026-10.zip",
            "2026-10-31T16:00:00Z SYN-USDT-SWAP-trades-2026-11-01.zip",
            "2026-11-01T16:00:00Z SYN-USDT-SWAP-trades-2026-11-02.zip",
            "2026-11-02T16:00:00Z Pages(OkxHistoryTrades)",
            "2026-11-02T19:59:50.001Z None(NotPublished)",
        ]
    );
}

/// A few days are taken as days; when one of them has no file, the month's own makes up for it.
#[test]
fn a_part_of_a_month_is_taken_by_days_if_they_are_there() {
    let okx = venue(Brand::Okx, MarketKind::Futures);
    let told = |files: Vec<String>| {
        let (from, to) = ("2026-10-04T16:00:00Z", "2026-10-07T16:00:00Z");
        planned(
            okx,
            "SYN-USDT-SWAP",
            from,
            to,
            "2026-12-01T00:00:00Z",
            having(files),
        )
    };
    let days = ["2026-10-05", "2026-10-06", "2026-10-07"].map(okx_day);
    let october = OKX_OCTOBER.to_owned();
    let all = told([&days[..], std::slice::from_ref(&october)].concat());
    assert_eq!(all.len(), 3);
    let short = told(vec![days[0].clone(), days[2].clone(), october]);
    assert_eq!(
        short,
        ["2026-10-04T16:00:00Z SYN-USDT-SWAP-trades-2026-10.zip"]
    );
    // Neither: the hole has a name.
    assert_eq!(
        told(vec![days[0].clone(), days[2].clone()]),
        [
            "2026-10-04T16:00:00Z SYN-USDT-SWAP-trades-2026-10-05.zip",
            "2026-10-05T16:00:00Z None(NoFile)",
            "2026-10-06T16:00:00Z SYN-USDT-SWAP-trades-2026-10-07.zip",
        ]
    );
}

/// A coin listed inside the period, on an exchange whose archive is all there is.
#[test]
fn days_before_a_listing_and_after_the_last_file_are_named() {
    let folder = "https://public.bybit.com/trading/SYNUSDT/";
    let names = ["2026-12-22", "2026-12-23", "2026-12-24"];
    let page: String = (names.iter())
        .map(|day| format!("href=\"SYNUSDT{day}.csv.gz\""))
        .collect();
    let mut files = having(names.map(|day| format!("{folder}SYNUSDT{day}.csv.gz")));
    files.files.insert(folder.into(), page.into_bytes());
    let told = planned(
        venue(Brand::Bybit, MarketKind::Futures),
        "SYNUSDT",
        "2026-12-20T00:00:00Z",
        "2026-12-26T00:00:00Z",
        "2026-12-25T21:00:00Z",
        files,
    );
    assert_eq!(
        told,
        [
            "2026-12-20T00:00:00Z None(NoFile)",
            "2026-12-22T00:00:00Z SYNUSDT2026-12-22.csv.gz",
            "2026-12-23T00:00:00Z SYNUSDT2026-12-23.csv.gz",
            "2026-12-24T00:00:00Z SYNUSDT2026-12-24.csv.gz",
            "2026-12-25T00:00:00Z None(NotPublished)",
        ]
    );
}

/// Gate has months only, and November's futures were not out on 25 December: the exchange is asked
/// for them, as far back as it answers.
#[test]
fn a_month_that_is_late_is_asked_of_the_exchange() {
    let file = |kind: &str, month: &str| {
        format!("https://download.gatedata.org/{kind}/{month}/SYN_USDT-{month}.csv.gz")
    };
    let gate = |kind, files| {
        let (from, to) = ("2026-10-20T00:00:00Z", "2026-12-25T00:00:00Z");
        planned(
            venue(Brand::Gate, kind),
            "SYN_USDT",
            from,
            to,
            "2026-12-25T21:00:00Z",
            files,
        )
    };
    assert_eq!(
        gate(
            MarketKind::Futures,
            having([file("futures_usdt/trades", "202610")])
        ),
        [
            "2026-10-20T00:00:00Z SYN_USDT-202610.csv.gz",
            "2026-11-01T00:00:00Z Pages(GateFuturesTrades)",
        ]
    );
    // Spot answers for 28 days only: what is older waits for its file.
    assert_eq!(
        gate(MarketKind::Spot, having([file("spot/deals", "202610")])),
        [
            "2026-10-20T00:00:00Z SYN_USDT-202610.csv.gz",
            "2026-11-01T00:00:00Z None(NotPublished)",
            "2026-11-27T21:00:00Z Pages(GateSpotTrades)",
        ]
    );
}

/// An exchange with no files, one with nothing at all, and a market whose count is not known.
#[test]
fn what_cannot_be_had_says_why() {
    let now = "2026-12-25T21:00:00Z";
    let bitget = venue(Brand::BitGet, MarketKind::Spot);
    let told = planned(
        bitget,
        "SYNUSDT",
        "2026-09-01T00:00:00Z",
        now,
        now,
        Fake::default(),
    );
    assert_eq!(
        told,
        [
            "2026-09-01T00:00:00Z None(OutOfRetention)",
            "2026-09-28T21:00:00Z Pages(BitgetSpotFills)",
            "2026-12-25T20:59:50.001Z None(NotPublished)",
        ]
    );
    let nowhere = venue(Brand::Hyperliquid, MarketKind::Futures);
    let told = planned(
        nowhere,
        "SYN",
        "2026-09-01T00:00:00Z",
        now,
        now,
        Fake::default(),
    );
    assert_eq!(told, ["2026-09-01T00:00:00Z None(NoSource)"]);
    assert_eq!(reach(nowhere, None, at(now)), Err(NoReach::NoSource));
    let bybit = venue(Brand::Bybit, MarketKind::Futures);
    assert_eq!(
        reach(bybit, Some("SYNUSD"), at(now)),
        Err(NoReach::Unchecked)
    );
    let reach = reach(bybit, Some("SYNUSDT"), at(now)).unwrap();
    assert_eq!(reach.from_ms, at("2020-03-25T00:00:00Z"));
    // The 24th has not had its day and a half yet.
    assert_eq!(
        (reach.files_to_ms, reach.to_ms),
        (at("2026-12-24T00:00:00Z"), at("2026-12-24T00:00:00Z"))
    );
}

/// A host that refuses is no archive without the file: the two must not be mixed up.
#[test]
fn a_refusal_is_not_an_absent_file() {
    let mut fake = having([]);
    fake.troubles = vec![Trouble::Status(403, None)].into();
    let told = planned(
        venue(Brand::Bybit, MarketKind::Spot),
        "SYNUSDT",
        "2026-12-01T00:00:00Z",
        "2026-12-05T00:00:00Z",
        "2026-12-25T21:00:00Z",
        fake,
    );
    assert_eq!(told, ["2026-12-01T00:00:00Z None(Refused(\"HTTP 403\"))"]);
}
