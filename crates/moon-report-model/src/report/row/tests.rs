use super::*;

/// Chart preserves numeric text, unsigned strategy bits and absent legacy money.
#[test]
fn chart_keeps_legacy_values_and_drops_bad_required_cells() {
    let mut cells: [Cell; 22] = std::array::from_fn(|_| Cell::Null);
    cells[3] = Cell::Text("100".into());
    cells[4] = Cell::Real(101.0);
    cells[5] = Cell::Text("0.5".into());
    cells[6] = Cell::Int(1);
    cells[9] = Cell::Real(f64::INFINITY);
    cells[10] = Cell::Text("1".into());
    cells[12] = Cell::Blob(vec![1]);
    cells[14] = Cell::Int(0);
    cells[15] = Cell::Int(0);
    cells[18] = Cell::Int(0);
    cells[19] = Cell::Real(2.0);
    cells[20] = Cell::Text("1.0".into());
    cells[21] = Cell::Int(-1);
    let decoded = decode_chart_trade(RawRow(&cells)).unwrap();
    assert_eq!(
        (decoded.buy_date, decoded.close_date, decoded.buy_price),
        (100, 101, 0.5)
    );
    assert_eq!(decoded.close_stamp(), ReportStamp::Seconds(101));
    assert_eq!(decoded.corridor, Some((2.0, 1.0)));
    assert_eq!(
        (decoded.profit, decoded.quote, decoded.report_uid),
        (None, None, None)
    );
    assert_eq!(decoded.buy_set_ms, None);
    assert_eq!(decoded.strategy_wire_id(), u64::MAX);
    assert!(!decoded.emulator);

    cells[4] = Cell::Real(101.5);
    assert!(decode_chart_trade(RawRow(&cells)).is_none());
    cells[4] = Cell::Int(101);
    cells[6] = Cell::Text("NaN".into());
    assert!(decode_chart_trade(RawRow(&cells)).is_none());
}

/// Automation retains exact timing and name precedence while missing money stays missing.
#[test]
fn automation_separates_raw_text_and_numeric_facts() {
    let mut cells: [Cell; 21] = std::array::from_fn(|_| Cell::Null);
    cells[0] = Cell::Int(100);
    cells[1] = Cell::Int(100);
    cells[5] = Cell::Text("named <AT_TRADE>".into());
    cells[6] = Cell::Text(" Funding ".into());
    cells[7] = Cell::Real(1.5);
    cells[8] = Cell::Text("5".into());
    cells[15] = Cell::Int(3);
    cells[16] = Cell::Real(2.0);
    cells[17] = Cell::Int(100_800);
    cells[18] = Cell::Int(100_900);
    cells[19] = Cell::Int(7);
    cells[20] = Cell::Text("3".into());
    let axis = ReportAxis::identity_core_local();
    let trade = decode_automation_trade(
        RawRow(&cells),
        &axis,
        1,
        2,
        [Some("LIVE"), Some("ARCHIVE")],
        false,
    )
    .unwrap();
    assert_eq!((trade.open_ms, trade.close_ms), (Some(100_800), 100_900));
    assert_eq!(
        (
            trade.open_precision_ms,
            trade.close_precision_ms,
            trade.hold_sec
        ),
        (Some(1), 1, Some(0))
    );
    assert_eq!(
        (trade.name.as_str(), trade.name_at_trade),
        ("LIVE", Some("AT_TRADE"))
    );
    assert_eq!(
        (trade.reason, trade.sell_reason, trade.channel_name),
        (Reason::Funding, None, None)
    );
    assert_eq!(
        (
            trade.currency,
            trade.profit_native,
            trade.profit_usdt,
            trade.volume_usdt
        ),
        (Some("USDT"), None, None, Some(6.0))
    );
    assert_eq!(trade.entry, [Some(7.0), None]);

    cells[1] = Cell::Text("100".into());
    cells[16] = Cell::Blob(vec![2]);
    let legacy =
        decode_automation_trade(RawRow(&cells), &axis, 1, 2, [None, Some("ARCHIVE")], true)
            .unwrap();
    assert_eq!(
        (legacy.open_ms, legacy.open_precision_ms, legacy.volume_usdt),
        (None, None, None)
    );
    assert_eq!(
        (legacy.name.as_str(), legacy.sell_reason),
        ("ARCHIVE", Some(" Funding "))
    );
    cells[0] = Cell::Text("100".into());
    assert!(decode_automation_trade(RawRow(&cells), &axis, 1, 2, [None, None], false).is_none());
}

/// Both stored shapes of `channelname` give the strategy name.
#[test]
fn the_name_at_trade_is_read_from_both_channel_shapes() {
    assert_eq!(
        name_in_channel("Bot (strategy <MainShotL>)"),
        Some("MainShotL")
    );
    assert_eq!(name_in_channel("JoinKey: 17 <USDTPump>"), Some("USDTPump"));
    assert_eq!(name_in_channel("no name here"), None);
    assert_eq!(name_in_channel("<>"), None);
}

/// A bracket inside the name stays in it, and one outside the known shape does not get in.
///
/// Reading the last `<…>` for every shape shows `UP1>` as `UP1` and loses `UP1<` altogether.
#[test]
fn a_bracket_inside_the_name_stays_in_it() {
    for (channel, name) in [
        ("MoonShot: (strategy <UP1>>)", "UP1>"),
        ("MoonShot: (strategy <UP1<>)", "UP1<"),
        ("JoinKey: 17  <A<B>C>", "A<B>C"),
        ("Pump <5m> up: (strategy <UP1>)", "UP1"),
        ("(strategy <UP1>) price > 5", "UP1"),
        (" <UP1>", "UP1"),
    ] {
        assert_eq!(name_in_channel(channel), Some(name), "{channel:?}");
    }
    assert_eq!(name_in_channel("(strategy <>)"), None);
}

/// Keep both endpoint stamps when the seconds-only close precedes the precise buy.
#[test]
fn automation_keeps_inverted_mixed_precision_stamps() {
    use crate::trade::{ClosedTrade, TradeFacts};

    let mut cells: [Cell; 19] = std::array::from_fn(|_| Cell::Null);
    cells[0] = Cell::Int(100);
    cells[1] = Cell::Int(100);
    cells[17] = Cell::Int(100_800);
    let axis = ReportAxis::identity_core_local();
    let trade = decode_automation_trade(RawRow(&cells), &axis, 1, 2, [None; 2], false).unwrap();
    assert_eq!((trade.open_ms, trade.close_ms), (Some(100_800), 100_000));
    assert_eq!(trade.hold_sec, None);
    let mut facts = TradeFacts::sample(1, 2, "XALPHA", trade.close_ms, 0.0);
    facts.open_ms = trade.open_ms;
    facts.hold_sec = trade.hold_sec;
    assert_eq!(facts.hold_ms(), None);
    assert!((100_000..100_500).contains(&trade.close_ms));
}
