use super::*;

fn tape(market: &str, from_ms: i64, to_ms: i64) -> Tape {
    Tape {
        exchange_key: "4:00000000".into(),
        market: market.into(),
        coin: market.trim_end_matches("USDT").into(),
        from_ms,
        to_ms,
        marks: Vec::new(),
    }
}

fn stretch(market: Option<&str>, from_ms: i64, to_ms: i64) -> Stretch {
    Stretch {
        market: market.map(str::to_owned),
        from_ms,
        to_ms,
    }
}

#[test]
fn a_stretch_takes_the_part_of_a_tape_inside_it_and_no_minute_twice() {
    let tapes = vec![
        tape("BUSDT", 5_000, 9_000),
        tape("AUSDT", 1_000, 4_000),
        tape("AUSDT", 100, 500),
    ];
    let select = [
        stretch(Some("AUSDT"), 2_000, 3_000),
        // A part that runs over the first one, and another market beside it.
        stretch(None, 2_500, 10_000),
    ];
    let pieces = pieces_of(tapes, &select);
    let told: Vec<_> = (pieces.iter())
        .map(|piece| (&*piece.tape.market, piece.trade, piece.tape.from_ms))
        .collect();
    // The tape itself stays whole: what lies before the part is the run-up of its candles.
    assert_eq!(
        told,
        [
            ("AUSDT", (2_000, 4_000), 1_000),
            ("BUSDT", (5_000, 9_000), 5_000)
        ]
    );
}

/// A set may hold a part of a tape: a selection over it takes what both have, and not the rest of the
/// tape again.
#[test]
fn a_selection_over_a_set_stays_inside_the_set() {
    let laid = pieces_of(
        vec![tape("AUSDT", 1_000, 9_000)],
        &[
            stretch(Some("AUSDT"), 2_000, 3_000),
            stretch(Some("AUSDT"), 6_000, 7_000),
        ],
    );
    let told: Vec<_> = (narrowed(laid, &[stretch(None, 2_500, 8_000)]).iter())
        .map(|piece| piece.trade)
        .collect();
    assert_eq!(told, [(2_500, 3_000), (6_000, 7_000)]);
}

#[test]
fn a_variant_changes_only_strategies_of_the_run_in_their_own_spelling() {
    let changed = |id: &str| Changed {
        name: "v".into(),
        changes: vec![Change {
            strategy_id: json!(id),
            fields: BTreeMap::from([
                ("AutoBuy".to_owned(), json!(false)),
                ("StopLoss".to_owned(), json!(-1.5)),
                ("CoinsWhiteList".to_owned(), json!("BTC,ETH")),
            ]),
        }],
    };
    let of = changes_of(&changed("18446744073709551615"), &[7, u64::MAX]).unwrap();
    let field = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    assert_eq!(
        of[&u64::MAX],
        [
            field("AutoBuy", "NO"),
            field("CoinsWhiteList", "BTC,ETH"),
            field("StopLoss", "-1.5")
        ]
    );
    assert!(changes_of(&changed("8"), &[7]).is_err());
}
