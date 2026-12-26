use super::*;

/// The trades of a file given by its lines: number, time, price, quantity, side.
fn read(route: BulkRoute, lines: &str) -> Vec<(Option<u64>, i64, f32, f32, Side)> {
    let mut reader = Reader::new(route);
    let rows = lines.lines().filter_map(|line| reader.read(line).unwrap());
    rows.map(|Row { id, tick }| (id, tick.time_ms as i64, tick.price, tick.qty, tick.side))
        .collect()
}

/// Invented rows in the shapes of the real files, each archive's own.
#[test]
fn every_layout_reads_as_its_exchange_means_it() {
    use BulkRoute::*;
    use Side::{Buy, Sell};
    let agg = "agg_trade_id,price,quantity,first_trade_id,last_trade_id,transact_time,is_buyer_maker\n\
               7,12.5,3.0,20,21,1797724800004,true";
    assert_eq!(
        read(BinanceUm, agg),
        [(Some(7), 1_797_724_800_004, 12.5, 3.0, Sell)]
    );
    // No heading, and microseconds.
    let agg = "7,12.5,3.0,20,21,1797724801585737,False,True";
    assert_eq!(
        read(BinanceSpot, agg),
        [(Some(7), 1_797_724_801_585, 12.5, 3.0, Buy)]
    );
    let bybit = "timestamp,symbol,side,size,price,tickDirection,trdMatchID,grossValue,homeNotional,foreignNotional\n\
                 1797724800.3966,SYN,Sell,40,2.5,PlusTick,x,1,16,40";
    assert_eq!(
        read(BybitTrading, bybit),
        [(None, 1_797_724_800_397, 2.5, 16.0, Sell)]
    );
    // The heading may be a cell short of the rows.
    let bybit = "id,timestamp,price,volume,side\n1,1797724800396,7.5,10.25,buy,0";
    assert_eq!(
        read(BybitSpot, bybit),
        [(Some(1), 1_797_724_800_396, 7.5, 10.25, Buy)]
    );
    let okx = "instrument_name,trade_id,side,price,size,created_time,source\n\
               SYN-USDT-SWAP,9,sell,0.5,77.0,1797696001894,0";
    assert_eq!(
        read(OkxSwap, okx),
        [(Some(9), 1_797_696_001_894, 0.5, 77.0, Sell)]
    );
    let okx =
        "instrument_name,trade_id,side,price,size,created_time\nSYN-USDT,9,BUY,0.5,7,1647273600519";
    assert_eq!(
        read(OkxSpot, okx),
        [(Some(9), 1_647_273_600_519, 0.5, 7.0, Buy)]
    );
    // Cut to the millisecond, as Gate's own requests answer; a whole one is not cut below itself.
    let gate = "1791979255.959544,59,12.5,-10\n1580515166.646000, 60, 12.500000, 575";
    assert_eq!(
        read(GateFutures, gate),
        [
            (Some(59), 1_791_979_255_959, 12.5, 10.0, Sell),
            (Some(60), 1_580_515_166_646, 12.5, 575.0, Buy),
        ]
    );
    let gate = "1795910496.425086,59,9.5,1.25,2\n1795910498.351502,60,9.5,14.5,1";
    assert_eq!(
        read(GateSpot, gate),
        [
            (None, 1_795_910_496_425, 9.5, 1.25, Sell),
            (None, 1_795_910_498_351, 9.5, 14.5, Buy),
        ]
    );
}

/// A row that does not read is the file's end, not a trade the less.
#[test]
fn a_bad_row_is_an_error() {
    for (route, lines) in [
        (BulkRoute::GateFutures, "1791979255.9,59,12.5"),
        (BulkRoute::GateSpot, "1791979255.9,59,12.5,1.0,3"),
        (BulkRoute::GateFutures, "1791979255.9,x,12.5,1.0"),
        (BulkRoute::OkxSpot, "SYN-USDT,9,buy,0.5,7,1647273600519"),
        (BulkRoute::BybitSpot, "id,timestamp,price,side"),
        (BulkRoute::BinanceUm, "7,nan,3.0,20,21,1797724800004,true"),
    ] {
        let read = Reader::new(route).read(lines);
        assert!(matches!(read, Err(Halt::Damaged(_))), "{route:?}");
    }
}
