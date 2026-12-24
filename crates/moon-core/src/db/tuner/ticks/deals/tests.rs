//! The deal read on an in-memory replica: the millisecond gate, the deltas, the order.

use rusqlite::Connection;

use super::*;
use crate::db::tuner::tuner_source_on;

/// The raw comment is scanned before kinds resolve; only the matching kind keeps its detect.
#[test]
fn drops_detect_kept_on_drops_only() {
    let conn = replica();
    conn.execute_batch("ALTER TABLE orders_rep ADD COLUMN comment TEXT;
        UPDATE orders_rep SET comment = ' DropsDetection: CORE_A USDT-XALPHA PriceIsLow: true xPriceDelta: 3.0';").unwrap();
    let (q, src) = tuner_source_on(&conn, &scope()).unwrap();
    let mut read = read_on(&conn, &q, &src).unwrap();
    overlay_hook_detect(&conn, &q, &mut read.deals).unwrap();
    assert!(read.deals.iter().all(|d| d.drops_detect.is_some()));
    read.deals[0].kind = super::super::drops::KIND_DROPS.into();
    read.deals[1].kind = KIND_MOONSTRIKE.into();
    keep_drops_detect_on_drops(&mut read.deals);
    assert_eq!(
        read.deals[0].drops_detect,
        Some(super::super::drops::DropsDetect {
            x_price_delta_pct: 3.0,
            price_is_low: true,
        })
    );
    assert_eq!(read.deals[1].drops_detect, None);
}

fn replica() -> Connection {
    let conn = Connection::open_in_memory().expect("in-memory database");
    conn.execute_batch(
        "CREATE TABLE orders_rep(
            reportuid INTEGER, core_uid INTEGER, strategyid INTEGER, coin TEXT,
            buydate INTEGER, closedate INTEGER, buydatems INTEGER, closedatems INTEGER,
            buyprice REAL, sellprice REAL, spentbtc REAL, profitbtc REAL, isshort INTEGER,
            sellreason TEXT, basecurrency INTEGER, d1h REAL, d3h REAL, pricebug REAL
         );
         INSERT INTO orders_rep VALUES
            (11, 7, 42, 'ACE', 100, 200, 100000, 200000, 99.0, 100.0, 1000.0, 10.0, 0,
             'Sell Price', 1, 4.2, 6.8, 0.5),
            (12, 7, 42, 'BEN', 150, 180, 150000, 180000, 50.0, 49.0, 500.0, -10.0, 1,
             'Auto Price Down', 1, NULL, -1.0, 0.0),
            (13, 7, 42, 'OLD', 110, 190, 0, 0, 1.0, 1.1, 100.0, 10.0, 0,
             'Sell Price', 1, 0.0, 0.0, 0.0),
            (14, 7, 42, 'ACE', 160, 170, 160000, 170000, 99.0, 99.0, 1000.0, -0.3, 0,
             'Funding', 1, 0.0, 0.0, 0.0),
            (15, 7, 0, 'BEN', 165, 175, 165000, 175000, 50.0, 51.0, 500.0, 10.0, 0,
             'Manual Sell', 1, 0.0, 0.0, 0.0);",
    )
    .expect("fixture");
    conn
}

fn scope() -> Query {
    Query {
        from: 1,
        to: 1_000,
        metric: crate::db::ProfitMetric::Percent,
        ..Default::default()
    }
}

#[test]
fn rows_with_stamps_become_deals_and_the_rest_are_counted() {
    let conn = replica();
    let (q, src) = tuner_source_on(&conn, &scope()).expect("source");
    let read = read_on(&conn, &q, &src).expect("read");
    assert_eq!(read.without_ms, 1, "the row without millisecond stamps");
    // The funding row and the no-strategy manual sell carry stamps and are still not deals.
    assert_eq!(read.service, 2, "the service rows");
    assert_eq!(
        read.untunable, 0,
        "the kind gate is applied after the kinds resolve, not here"
    );
    assert_eq!(read.deals.len(), 2);
    assert_eq!(
        read.all.n, 5,
        "the full baseline precedes every replay eligibility gate"
    );
    // The five percent results are +1, -2, +10, -0.03, +2, including the excluded rows.
    assert!((read.all.pf - 13.0 / 2.03).abs() < 1e-9);
    // Chronological by the millisecond close: BEN (180 000) before ACE (200 000).
    assert_eq!(read.deals[0].report_uid, 12);
    assert_eq!(read.deals[1].report_uid, 11);
    let ace = &read.deals[1];
    assert_eq!(ace.coin, "ACE");
    assert_eq!((ace.buy_ms, ace.close_ms), (100_000, 200_000));
    assert!(!ace.is_short && read.deals[0].is_short);
    assert_eq!(ace.sell_reason, "Sell Price");
    assert!((ace.deltas.d1h - 4.2).abs() < 1e-9);
    assert!((ace.deltas.d3h - 6.8).abs() < 1e-9);
    assert!((ace.deltas.pricebug - 0.5).abs() < 1e-9);
    // Percent metric: 10 / 1000 · 100.
    assert!((ace.fact_pnl - 1.0).abs() < 1e-9, "{}", ace.fact_pnl);
    // The scan leaves the USDT money to the overlay.
    assert_eq!(ace.profit, None);
}

/// All rows close together. The same number names a real UID and a replica record on one
/// core, and a second core reuses both. Each overlay must follow the trade through sorting.
#[test]
fn incomplete_trades_keep_their_own_money_leverage_and_detects() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE orders_rep(
            core_uid INTEGER, reportuid INTEGER, newrecid INTEGER, id INTEGER,
            profitbtc REAL, lev REAL, comment TEXT,
            strategyid INTEGER DEFAULT 42, coin TEXT DEFAULT 'XALPHA',
            buydate INTEGER DEFAULT 100, closedate INTEGER DEFAULT 200,
            buydatems INTEGER DEFAULT 100000, closedatems INTEGER DEFAULT 200000,
            buyprice REAL DEFAULT 10, sellprice REAL DEFAULT 11, spentbtc REAL DEFAULT 100,
            isshort INTEGER DEFAULT 0, sellreason TEXT DEFAULT 'Sell Price',
            basecurrency INTEGER DEFAULT 1
         );
         INSERT INTO orders_rep(core_uid, reportuid, newrecid, id, profitbtc, lev, comment) VALUES
            (9,   17,   30,   80,  61, 6, 'Depth: 6%'),
            (7,   17,   20,   81,  51, 5, 'Depth: 5%'),
            (9,    0,   17,   82,  41, 4, 'Depth: 4%'),
            (7, NULL,   18,   83,  31, 3, 'Depth: 3%'),
            (7,    0,   17,   84, -21, 2, 'Depth: 2%'),
            (7,  -17,   21,   85,  11, 1, 'Depth: 1%'),
            (7, NULL, NULL, NULL,  71, 7, 'Depth: 7%'),
            (7,    0,    0,    0,  81, 8, 'Depth: 8%');",
    )
    .unwrap();
    let (q, src) = tuner_source_on(&conn, &scope()).unwrap();
    let mut read = read_on(&conn, &q, &src).unwrap();
    let usdt = crate::db::tuner::tuner_source_usdt_on(&conn, &q)
        .unwrap()
        .unwrap();
    overlay_usdt_profit(&conn, &q, &usdt, &mut read.deals).unwrap();
    overlay_leverage(&conn, &q, &mut read.deals).unwrap();
    overlay_hook_detect(&conn, &q, &mut read.deals).unwrap();

    assert_eq!(
        read.all.n, 8,
        "even an unaddressable row contributes to Fact"
    );
    assert_eq!(read.untunable, 2);
    let expected = [
        ((7, DealId::ReportUid(-17)), -17, 21, 11.0, 1.0),
        ((7, DealId::RecordId(17)), 0, 17, -21.0, 2.0),
        ((7, DealId::RecordId(18)), 0, 18, 31.0, 3.0),
        ((9, DealId::RecordId(17)), 0, 17, 41.0, 4.0),
        ((7, DealId::ReportUid(17)), 17, 20, 51.0, 5.0),
        ((9, DealId::ReportUid(17)), 17, 30, 61.0, 6.0),
    ];
    assert_eq!(read.deals.len(), expected.len());
    for (deal, (key, uid, record, money, level)) in read.deals.iter().zip(expected) {
        assert_eq!(deal.key(), key);
        assert_eq!((deal.report_uid, deal.record_id), (uid, record));
        assert_eq!(deal.profit, Some(money));
        assert_eq!(deal.leverage, Some(level));
        assert_eq!(deal.hook_depth_pct, Some(level));
    }
}

/// A report source with no UID column can still address chart records by its own row ID.
#[test]
fn missing_uid_column_uses_the_same_record_as_chart_history() {
    let conn = replica();
    conn.execute_batch(
        "ALTER TABLE orders_rep RENAME COLUMN reportuid TO id;
         ALTER TABLE orders_rep ADD COLUMN newrecid INTEGER DEFAULT 0;
         ALTER TABLE orders_rep ADD COLUMN lev REAL;
         ALTER TABLE orders_rep ADD COLUMN comment TEXT;
         UPDATE orders_rep SET lev = 5, comment = 'Depth: 3%' WHERE id = 11;",
    )
    .unwrap();
    let (q, src) = tuner_source_on(&conn, &scope()).unwrap();
    let mut read = read_on(&conn, &q, &src).unwrap();
    overlay_leverage(&conn, &q, &mut read.deals).unwrap();
    overlay_hook_detect(&conn, &q, &mut read.deals).unwrap();

    let [first, second] = read.deals.as_slice() else {
        panic!("both stamped trades must be replayable")
    };
    assert_eq!(first.key(), (7, DealId::RecordId(12)));
    assert_eq!((first.leverage, first.hook_depth_pct), (None, None));
    assert_eq!(second.key(), (7, DealId::RecordId(11)));
    assert_eq!(
        (second.leverage, second.hook_depth_pct),
        (Some(5.0), Some(3.0))
    );
}

/// The USDT money of every deal comes off the USDT source in the same snapshot, keyed by the
/// row's `reportuid`: on this pure-USDT replica the source resolves native (already USDT) and
/// the overlay hands each deal its `profitbtc`, sign and all, while `fact_pnl` stays what the
/// metric made it.
#[test]
fn the_usdt_overlay_fills_profit_by_report_uid() {
    let conn = replica();
    let (q, src) = tuner_source_on(&conn, &scope()).expect("source");
    let mut read = read_on(&conn, &q, &src).expect("read");
    let usdt_src = crate::db::tuner::tuner_source_usdt_on(&conn, &q)
        .expect("usdt source")
        .expect("a pure-USDT replica is USDT as it is");
    overlay_usdt_profit(&conn, &q, &usdt_src, &mut read.deals).expect("overlay");
    let ben = &read.deals[0];
    let ace = &read.deals[1];
    assert_eq!((ben.report_uid, ace.report_uid), (12, 11));
    assert_eq!(ben.profit, Some(-10.0));
    assert_eq!(ace.profit, Some(10.0));
    assert!((ace.fact_pnl - 1.0).abs() < 1e-9, "per cent, not money");
    assert!(
        (ace.spent - 1000.0).abs() < 1e-9,
        "the spend stays the scan's"
    );
    // A NULL delta reads as zero, never as a missing row.
    assert_eq!(read.deals[0].deltas.d1h, 0.0);
    assert!(
        read.deals.iter().all(|d| d.kind.is_empty()),
        "kinds are resolved by the caller"
    );
}

/// The entry order's creation and its saved corridor come with the row where the core filed
/// them; a zero, a creation after the fill and a half corridor read as not filed, and a replica
/// without the columns (the fixture above) reads them all as absent.
#[test]
fn the_orders_creation_and_corridor_are_read_where_filed() {
    let conn = Connection::open_in_memory().expect("in-memory database");
    conn.execute_batch(
        "CREATE TABLE orders_rep(
            reportuid INTEGER, core_uid INTEGER, strategyid INTEGER, coin TEXT,
            buydate INTEGER, closedate INTEGER, buydatems INTEGER, closedatems INTEGER,
            buyprice REAL, sellprice REAL, spentbtc REAL, profitbtc REAL, isshort INTEGER,
            sellreason TEXT, basecurrency INTEGER, buysetdatems INTEGER,
            buycorridordown REAL, buycorridorup REAL
         );
         INSERT INTO orders_rep VALUES
            (21, 7, 42, 'ACE', 100, 200, 100000, 200000, 99.0, 100.0, 1000.0, 10.0, 0,
             'Sell Price', 1, 95000, 99.6, 98.1),
            (22, 7, 42, 'ACE', 110, 210, 110000, 210000, 99.0, 100.0, 1000.0, 10.0, 0,
             'Sell Price', 1, 0, 0.0, 0.0),
            (23, 7, 42, 'ACE', 120, 220, 120000, 220000, 99.0, 100.0, 1000.0, 10.0, 0,
             'Sell Price', 1, 120001, 99.6, 0.0);",
    )
    .expect("fixture");
    let (q, src) = tuner_source_on(&conn, &scope()).expect("source");
    let read = read_on(&conn, &q, &src).expect("read");
    let by_uid = |uid| {
        read.deals
            .iter()
            .find(|d| d.report_uid == uid)
            .expect("deal")
    };
    assert_eq!(by_uid(21).buy_set_ms, Some(95_000));
    assert_eq!(by_uid(21).corridor, Some((99.6, 98.1)));
    assert_eq!((by_uid(22).buy_set_ms, by_uid(22).corridor), (None, None));
    assert_eq!((by_uid(23).buy_set_ms, by_uid(23).corridor), (None, None));
    let old_conn = replica();
    let (old_q, old_src) = tuner_source_on(&old_conn, &scope()).expect("source");
    let old = read_on(&old_conn, &old_q, &old_src).expect("read");
    assert!(
        old.deals
            .iter()
            .all(|d| d.buy_set_ms.is_none() && d.corridor.is_none())
    );
}

/// A deal's stamps leave the read on true UTC: the tape it is replayed against, the station
/// request and the strategy version boundaries are all true UTC, and a core eight hours behind
/// UTC would otherwise ask for, and replay over, a stretch eight hours before its trade (#1070).
/// A core measured on UTC reads exactly as stored, and the order is by the true close.
#[test]
fn stamps_are_lifted_onto_true_utc_by_each_cores_offset() {
    let conn = Connection::open_in_memory().expect("in-memory database");
    conn.execute_batch(
        "CREATE TABLE orders_rep(
            reportuid INTEGER, core_uid INTEGER, strategyid INTEGER, coin TEXT,
            buydate INTEGER, closedate INTEGER, buydatems INTEGER, closedatems INTEGER,
            buyprice REAL, sellprice REAL, spentbtc REAL, profitbtc REAL, isshort INTEGER,
            sellreason TEXT, basecurrency INTEGER, buysetdatems INTEGER
         );
         INSERT INTO orders_rep VALUES
            (31, 7, 42, 'ACE', 100, 200, 100250, 200750, 99.0, 100.0, 1000.0, 10.0, 0,
             'Sell Price', 1, 95000),
            (32, 8, 42, 'BEN', 900, 1000, 900000, 1000000, 99.0, 100.0, 1000.0, 10.0, 0,
             'Sell Price', 1, 899000);",
    )
    .expect("fixture");
    crate::db::rep::core_offset::ensure_table(&conn).expect("offset table");
    // Core 7 runs on UTC-08:00, core 8 on UTC, both measured since before every row.
    crate::db::rep::core_offset::store_segment(&conn, 7, 0, -8 * 3_600, 0, "ping")
        .expect("segment");
    crate::db::rep::core_offset::store_segment(&conn, 8, 0, 0, 0, "ping").expect("segment");
    let q = Query {
        to: 100_000,
        ..scope()
    };
    let (q, src) = tuner_source_on(&conn, &q).expect("source");
    let read = read_on(&conn, &q, &src).expect("read");
    const EIGHT_HOURS_MS: i64 = 8 * 3_600_000;
    let ids: Vec<_> = read.deals.iter().map(|d| d.report_uid).collect();
    assert_eq!(
        ids,
        [32, 31],
        "core 7's close is the later one once both are on true UTC"
    );
    let (ben, ace) = (&read.deals[0], &read.deals[1]);
    assert_eq!(
        (ace.buy_ms, ace.close_ms, ace.buy_set_ms),
        (
            100_250 + EIGHT_HOURS_MS,
            200_750 + EIGHT_HOURS_MS,
            Some(95_000 + EIGHT_HOURS_MS)
        )
    );
    assert_eq!(
        (ben.buy_ms, ben.close_ms, ben.buy_set_ms),
        (900_000, 1_000_000, Some(899_000))
    );
}

#[test]
fn a_replica_without_the_stamp_columns_yields_no_deals() {
    let conn = Connection::open_in_memory().expect("in-memory database");
    conn.execute_batch(
        "CREATE TABLE orders_rep(
            closedate INTEGER, core_uid INTEGER, profitbtc REAL, spentbtc REAL,
            basecurrency INTEGER
         );
         INSERT INTO orders_rep VALUES (100, 1, 10.0, 100.0, 1);",
    )
    .expect("fixture");
    let (q, src) = tuner_source_on(&conn, &scope()).expect("source");
    let read = read_on(&conn, &q, &src).expect("read");
    assert!(read.deals.is_empty());
    assert_eq!(read.without_ms, 1);
}

/// Retaining hook spans would feed unsupported hook rules; only strike detects survive resolution.
#[test]
fn strike_detect_survives_overlay_only_on_strikes() {
    let conn = Connection::open_in_memory().expect("in-memory database");
    conn.execute_batch(
        "CREATE TABLE orders_rep(
            reportuid INTEGER, core_uid INTEGER, strategyid INTEGER, coin TEXT,
            buydate INTEGER, closedate INTEGER, buydatems INTEGER, closedatems INTEGER,
            buyprice REAL, sellprice REAL, spentbtc REAL, profitbtc REAL, isshort INTEGER,
            sellreason TEXT, basecurrency INTEGER, comment TEXT
         );
         INSERT INTO orders_rep VALUES
            (21, 7, 42, 'XALPHA', 100, 200, 100000, 200000, 1.0, 1.01, 100.0, 1.0, 0,
             'Sell Price', 1, ' MoonStrike USDT-XALPHA [Long] TradePrice: 1.0 Depth: 4.00 Vol: 1$'),
            (22, 7, 43, 'XBETA', 110, 210, 110000, 210000, 1.0, 1.01, 100.0, 1.0, 0,
             'Sell Price', 1, ' Other USDT-XBETA TradePrice: 1.0 Depth: 4.00 Vol: 1$'),
            (23, 7, 44, 'XGAMMA', 110, 210, 110000, 210000, 102.0, 110.0, 100.0, 1.0, 0,
             'Sell Price', 1, 'Hook Long Depth: 10% AbsHigh: 9 High: 110 Min: 100'),
            (24, 7, 45, 'XDELTA', 110, 210, 110000, 210000, 102.0, 110.0, 100.0, 1.0, 1,
             'Sell Price', 1, 'Hook Short Depth: 10% High: 110 Min: 100'),
            (25, 7, 46, 'XEPSILON', 110, 210, 110000, 210000, 102.0, 110.0, 100.0, 1.0, 0,
             'Sell Price', 1, 'Other Depth: 10% High: 110 Min: 100');",
    )
    .expect("fixture");
    let (q, src) = tuner_source_on(&conn, &scope()).expect("source");
    let mut read = read_on(&conn, &q, &src).expect("read");
    overlay_hook_detect(&conn, &q, &mut read.deals).expect("overlay");
    for deal in &mut read.deals {
        deal.kind = match deal.report_uid {
            21 => KIND_MOONSTRIKE.into(),
            23 | 24 => super::super::hook::KIND_MOONHOOK.into(),
            _ => "PumpsDetection".into(),
        };
    }
    keep_strike_detect_on_strikes(&mut read.deals);
    let by_uid = |uid: i64| {
        read.deals
            .iter()
            .find(|d| d.report_uid == uid)
            .expect("deal")
    };
    let strike = by_uid(21).strike_detect.expect("the strike's detect");
    assert_eq!((strike.depth_pct, strike.trade_price), (4.0, 1.0));
    assert_eq!(by_uid(22).strike_detect, None);
    assert_eq!(by_uid(23).strike_detect, None);
    assert_eq!(by_uid(24).strike_detect, None);
    assert_eq!(by_uid(25).strike_detect, None);
    // Neither comment is a hook's: the bare depth carries no per-cent sign.
    assert_eq!(by_uid(21).hook_depth_pct, None);
}

/// The leverage overlay reads `lev` off the raw rows keyed by `(core_uid, reportuid)`: a source
/// without the column leaves every deal without leverage, a zero `lev` reads as none, and another
/// core's row under the same report uid never lends a deal its leverage.
#[test]
fn the_leverage_overlay_reads_lev_by_core_and_report_uid() {
    let conn = replica();
    let (q, src) = tuner_source_on(&conn, &scope()).expect("source");
    let mut read = read_on(&conn, &q, &src).expect("read");
    let uids: Vec<i64> = read.deals.iter().map(|d| d.report_uid).collect();
    assert_eq!(uids, vec![12, 11], "BEN closes before ACE");

    // The fixture has no `lev` column: nothing to read, nothing filled.
    overlay_leverage(&conn, &q, &mut read.deals).expect("overlay without lev");
    assert!(read.deals.iter().all(|d| d.leverage.is_none()));

    // ACE ran at 5x, BEN at a zero `lev`; a row of core 9 reuses BEN's report uid at 3x.
    conn.execute_batch(
        "ALTER TABLE orders_rep ADD COLUMN lev REAL;
         UPDATE orders_rep SET lev = 5.0 WHERE reportuid = 11;
         UPDATE orders_rep SET lev = 0.0 WHERE reportuid = 12;
         INSERT INTO orders_rep (reportuid, core_uid, strategyid, coin, buydate, closedate,
                                 buydatems, closedatems, lev)
            VALUES (12, 9, 42, 'BEN', 150, 180, 150000, 180000, 3.0);",
    )
    .expect("add lev");
    overlay_leverage(&conn, &q, &mut read.deals).expect("overlay with lev");
    assert_eq!(
        read.deals[0].leverage, None,
        "a zero lev and another core's row"
    );
    assert_eq!(read.deals[1].leverage, Some(5.0));
}

/// A deal's zone is its own core's, as measured at its entry and not later; a core nobody measured
/// is on UTC, as its stamps are read. The seconds an old offset carries are not the zone's.
#[test]
fn a_deals_zone_is_its_cores_at_the_entry() {
    use crate::db::report_axis::{OffsetSegment, ReportAxis};
    let segment = |from_utc, offset_secs| OffsetSegment {
        from_utc,
        offset_secs,
    };
    let measured = HashMap::from([(7, vec![segment(0, 10_797), segment(2_000, -19_770)])]);
    let read = DealsRead {
        axis: ReportAxis::from_measured(measured, jiff::tz::TimeZone::UTC),
        ..Default::default()
    };
    let zone = |core_uid, buy_s: i64| {
        read.zone_minutes(&Deal {
            core_uid,
            buy_ms: buy_s * 1_000 + 500,
            ..super::super::fixtures::deal()
        })
    };
    assert_eq!((zone(7, 1_000), zone(7, 1_999)), (180, 180));
    assert_eq!((zone(7, 2_000), zone(8, 1_000)), (-330, 0));
}
