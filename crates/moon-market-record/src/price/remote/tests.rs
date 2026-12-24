use super::super::ring::{Point, Segment};
use super::super::store::{Filed, Store, open_read, read_conn};
use super::*;

const EX: &str = "ex:00000000";

/// Secondary-group keys must survive station listing and fetching before the replay reads them.
#[test]
fn station_prices_preserve_group_keys_and_market_specific_pull_edges() {
    let mut store = Store::in_memory().unwrap();
    let mut secondary = filed("XALPHA-USDC", 1_000, 2_000, &[(1_000, 7.0)]);
    secondary.exchange.push_str("|USDC");
    store
        .write(&[secondary, filed("BTCUSDT", 1_000, 2_000, &[(1_000, 3.0)])])
        .unwrap();
    let held = index_conn(store.conn(), 0, None, usize::MAX)
        .unwrap()
        .markets;
    let wants = lacking_with(
        held,
        |_, market| {
            if market == "XALPHA-USDC" {
                2_000
            } else {
                1_500
            }
        },
        |_, _, _, _| Ok(Vec::new()),
    )
    .unwrap();
    assert_eq!(wants[0].spans, vec![(1_000, 1_500)]);
    assert_eq!(wants[1].exchange, "ex:00000000|USDC");
    assert_eq!(wants[1].spans, vec![(1_000, 2_000)]);
    let answer = fetch_conn(store.conn(), &wants, usize::MAX).unwrap();
    assert_eq!(answer.pieces.len(), 2);
    let data = checked(&answer.pieces[1]).unwrap();
    assert_eq!(codec::decode(1_000, &data).unwrap()[0].bid, 7.0);
}

fn filed(market: &str, from_ms: i64, to_ms: i64, bids: &[(i64, f64)]) -> Filed {
    Filed {
        exchange: EX.to_owned(),
        market: market.to_owned(),
        segment: Segment {
            from_ms,
            to_ms,
            points: bids
                .iter()
                .map(|&(t_ms, bid)| Point {
                    t_ms,
                    bid,
                    ask: bid + 1.0,
                    mark: bid + 0.5,
                })
                .collect(),
            funding: Vec::new(),
        },
    }
}

/// A station file: two abutting segments and a gap on X, one old segment on Y.
fn station() -> Store {
    let mut store = Store::in_memory().unwrap();
    store
        .write(&[
            filed("XUSDT", 1_000, 1_999, &[(1_000, 1.0), (1_500, 1.1)]),
            filed("XUSDT", 2_000, 2_999, &[(2_000, 1.1), (2_500, 1.2)]),
            filed("XUSDT", 5_000, 5_999, &[(5_000, 1.3)]),
            filed("YUSDT", 100, 199, &[(100, 7.0)]),
        ])
        .unwrap();
    store
}

fn temp_path(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "moon-price-pull-{name}-{}-{}",
        std::process::id(),
        crate::clock::now_unix_ms_i64()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("market_prices.sqlite")
}

#[test]
fn the_index_lists_stretches_since_and_pages_without_losing_any() {
    let store = station();
    let whole = index_conn(store.conn(), 500, None, usize::MAX).unwrap();
    assert_eq!(whole.resume, None);
    assert_eq!(
        whole.markets,
        vec![PriceHeld {
            exchange: EX.into(),
            market: "XUSDT".into(),
            spans: vec![(1_000, 2_999), (5_000, 5_999)],
        }],
        "abutting segments are one stretch, a gap splits, Y ended before `since`"
    );
    // A budget of one segment per page: every page gets further, and together they say the same.
    let mut got = Vec::new();
    let mut after = None;
    for _ in 0..10 {
        let page = index_conn(store.conn(), 500, after.as_ref(), 1).unwrap();
        assert!(!page.markets.is_empty());
        got.extend(page.markets);
        match page.resume {
            Some(key) => after = Some(key),
            None => break,
        }
    }
    let spans: Vec<_> = got.iter().flat_map(|m| m.spans.iter().copied()).collect();
    assert_eq!(
        Coverage::from_spans(spans).spans(),
        &[(1_000, 2_999), (5_000, 5_999)]
    );
}

#[test]
fn a_fetch_cuts_segments_to_the_stretch_and_resumes_past_its_budget() {
    let store = station();
    let want = TapeWant {
        exchange: EX.into(),
        market: "XUSDT".into(),
        spans: vec![(1_700, 2_200), (5_500, 9_000)],
    };
    let all = fetch_conn(store.conn(), std::slice::from_ref(&want), usize::MAX).unwrap();
    assert_eq!(all.resume, None);
    let bounds: Vec<_> = all.pieces.iter().map(|p| (p.from_ms, p.to_ms)).collect();
    assert_eq!(bounds, vec![(1_700, 1_999), (2_000, 2_200), (5_500, 5_999)]);
    // Room for one piece: the answer says where the next one starts.
    let first = fetch_conn(
        store.conn(),
        std::slice::from_ref(&want),
        all.pieces[0].data.len() + PIECE_OVERHEAD,
    )
    .unwrap();
    assert_eq!(first.pieces.len(), 1);
    assert_eq!(
        first.resume,
        Some(TapeResume {
            item: 0,
            from_ms: 2_000
        })
    );
}

#[test]
fn what_the_terminal_files_reads_back_as_the_station_recorded_it() {
    let store = station();
    let want = TapeWant {
        exchange: EX.into(),
        market: "XUSDT".into(),
        spans: vec![(1_700, 2_700)],
    };
    let answer = fetch_conn(store.conn(), std::slice::from_ref(&want), usize::MAX).unwrap();
    let path = temp_path("roundtrip");
    let mut importer = Importer::open_at(&path).unwrap();
    for piece in &answer.pieces {
        importer.add(&want, piece).unwrap();
    }
    importer.finish().unwrap();
    assert_eq!((importer.filed, importer.refused), (2, 0));
    let conn = open_read(&path).unwrap().unwrap();
    let spans = read_conn(&conn, EX, "XUSDT", 0, 10_000).unwrap();
    let shape: Vec<_> = spans
        .iter()
        .map(|s| {
            (
                s.from_ms,
                s.to_ms,
                s.samples
                    .iter()
                    .map(|p| (p.t_ms, p.bid))
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    // 1 700 holds what the station held since 1 500; one unbroken stretch across the seam.
    assert_eq!(
        shape,
        vec![(1_700, 2_700, vec![(1_700, 1.1), (2_500, 1.2)])]
    );
}

#[test]
fn the_terminal_never_replaces_its_own_segment_and_refuses_a_broken_piece() {
    let path = temp_path("own");
    {
        let mut own = Store::open(&path).unwrap();
        own.write(&[filed("XUSDT", 1_000, 1_999, &[(1_000, 42.0)])])
            .unwrap();
    }
    let station = station();
    let want = TapeWant {
        exchange: EX.into(),
        market: "XUSDT".into(),
        spans: vec![(1_000, 1_999)],
    };
    let answer = fetch_conn(station.conn(), std::slice::from_ref(&want), usize::MAX).unwrap();
    let mut importer = Importer::open_at(&path).unwrap();
    importer.add(&want, &answer.pieces[0]).unwrap();
    let broken = PricePiece {
        data: "not base64!".into(),
        ..answer.pieces[0].clone()
    };
    importer.add(&want, &broken).unwrap();
    // A piece that overlaps the file's own segment without sharing its start is left out too.
    let shifted = PricePiece {
        from_ms: 900,
        ..answer.pieces[0].clone()
    };
    importer.add(&want, &shifted).unwrap();
    importer.finish().unwrap();
    assert_eq!(
        (importer.filed, importer.refused, importer.overlapped),
        (0, 1, 2)
    );
    let conn = open_read(&path).unwrap().unwrap();
    let spans = read_conn(&conn, EX, "XUSDT", 0, 10_000).unwrap();
    assert_eq!(spans[0].samples[0].bid, 42.0, "the terminal's own stays");
}

#[test]
fn a_run_younger_than_the_edge_pulls_up_to_its_own_first_stamp() {
    // Started a minute ago: the recorder holds nothing older, so a trade the station recorded
    // eleven minutes back — inside the old edge — is asked in full, not left empty for the run.
    let now = 1_000_000_000;
    let started = now - 60_000;
    let trade = (now - 660_000, now - 300_000);
    let held = vec![PriceHeld {
        exchange: EX.into(),
        market: "XUSDT".into(),
        spans: vec![(trade.0, now - 30_000)],
    }];
    let wants = lacking_with(
        held,
        |_, _| pull_edge_ms(now, Some(started)),
        |_, _, _, _| Ok(Vec::new()),
    )
    .unwrap();
    assert_eq!(wants.len(), 1);
    let asked = wants[0].spans.last().unwrap().1;
    assert!(asked >= trade.1, "the trade's exit is asked: {asked}");
    assert!(
        asked < started,
        "nothing the recorder may file is asked: {asked}"
    );
}

#[test]
fn each_exchange_is_cut_at_its_own_start() {
    // One exchange recording for an hour keeps the edge; one whose core has not sent a list yet
    // has filed nothing and is asked up to now, short of the settle.
    let now = 1_000_000_000;
    let span = (now - PULL_EDGE_MS - 60_000, now - 5_000);
    let held = ["1:00000000", "2:00000000"]
        .map(|exchange| PriceHeld {
            exchange: exchange.into(),
            market: "XUSDT".into(),
            spans: vec![span],
        })
        .to_vec();
    let since = |exchange: &str| (exchange == "1:00000000").then_some(now - 3_600_000);
    let wants = lacking_with(
        held,
        |exchange, _| pull_edge_ms(now, since(exchange)),
        |_, _, _, _| Ok(Vec::new()),
    )
    .unwrap();
    let ends: Vec<i64> = wants.iter().map(|w| w.spans[0].1).collect();
    assert_eq!(ends, vec![now - PULL_EDGE_MS, now - 5_000]);
}

#[test]
fn lacking_is_what_the_station_holds_minus_what_is_here_before_the_edge() {
    let now = 1_000_000_000;
    let edge = now - PULL_EDGE_MS;
    let held = vec![
        PriceHeld {
            exchange: EX.into(),
            market: "XUSDT".into(),
            spans: vec![(1_000, 4_999)],
        },
        // Same market on the next page, and one reaching past the edge.
        PriceHeld {
            exchange: EX.into(),
            market: "XUSDT".into(),
            spans: vec![(5_000, 5_999), (edge - 100, edge + 5_000)],
        },
        // Wholly held here: not asked.
        PriceHeld {
            exchange: EX.into(),
            market: "YUSDT".into(),
            spans: vec![(100, 199)],
        },
    ];
    let wants = lacking_with(
        held,
        |_, _| pull_edge_ms(now, Some(0)),
        |_, market, _, _| {
            Ok(match market {
                "XUSDT" => vec![(2_000, 2_999)],
                _ => vec![(0, 500)],
            })
        },
    )
    .unwrap();
    assert_eq!(
        wants,
        vec![TapeWant {
            exchange: EX.into(),
            market: "XUSDT".into(),
            spans: vec![(1_000, 1_999), (3_000, 5_999), (edge - 100, edge)],
        }]
    );
}
/// Only the active writer's file withholds the ranges that may still reach its queue.
#[test]
fn price_pull_watermark_only_clips_the_running_database() {
    use super::super::{RuntimeConfig, Window, Writer};
    use std::path::PathBuf;
    use std::sync::{Arc, OnceLock};
    use std::time::Duration;

    static PATH: OnceLock<PathBuf> = OnceLock::new();
    let temp = tempfile::tempdir().unwrap();
    let live = temp.path().join("live.sqlite");
    let offline = temp.path().join("offline.sqlite");
    drop(Store::open(&live).unwrap());
    Store::open(&offline)
        .unwrap()
        .write(&[filed("UNIT_01", 11_000, 12_000, &[(11_000, 1.0)])])
        .unwrap();
    PATH.set(live.clone()).unwrap();

    let config = RuntimeConfig {
        database_path: || PATH.get().unwrap().clone(),
        window: || Window {
            margin_ms: 0,
            long_ms: 0,
            tail_ms: 0,
        },
        retention_edge_ms: |_| None,
        tapes: || Ok(crate::ids::KeepMap::new()),
    };
    let writer = Writer::default();
    writer.start(config).unwrap();
    // The second start also waits for the writer's resolved path to be available.
    let runtime = writer.start(config).unwrap();
    runtime.record_prices(Arc::from(EX), 15_000, Vec::new());

    let held = || {
        vec![PriceHeld {
            exchange: EX.into(),
            market: "UNIT_01".into(),
            spans: vec![(10_000, 20_000)],
        }]
    };
    assert_eq!(
        writer.lacking_at(&live, held(), 20_000).unwrap()[0].spans,
        [(10_000, 14_000)]
    );
    assert_eq!(
        writer.lacking_at(&offline, held(), 20_000).unwrap()[0].spans,
        [(10_000, 10_999), (12_001, 20_000)]
    );
    writer.shutdown(Duration::from_secs(10)).unwrap();
}
