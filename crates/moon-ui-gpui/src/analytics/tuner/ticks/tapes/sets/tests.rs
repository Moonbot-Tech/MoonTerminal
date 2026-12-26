use super::super::state::tests::tape;
use super::*;

fn stretch(exchange: &str, coin: &str, from_ms: i64, to_ms: i64) -> Stretch {
    Stretch {
        at: SetMarket {
            exchange: exchange.into(),
            market: format!("{coin}USDT"),
        },
        from_ms,
        to_ms,
    }
}

/// A stretch of a collection is played inside the tape that holds it, of which it may be a part; one
/// the store holds only in part is gone, and says so.
///
/// Mutation: take any tape that touches the stretch, and a run starts on prints that are not there.
#[test]
fn a_stretch_is_a_part_of_the_tape_that_holds_it_or_gone() {
    let held = [tape("a", "ACE", 200_000), tape("a", "ACE", 100_000)];
    let of = [
        stretch("a", "ACE", 110_000, 120_000),
        stretch("a", "ACE", 210_000, 260_000),
        stretch("b", "ACE", 210_000, 220_000),
        stretch("a", "ACE", 200_000, 259_999),
    ];
    let (tapes, cut) = cut_of(&of, &held, |_, market| market.to_string());
    let told: Vec<_> = (tapes.iter().zip(&cut.parts).zip(&cut.gone))
        .map(|((tape, &part), &gone)| (&*tape.exchange_key, tape.from_ms, part, gone))
        .collect();
    assert_eq!(
        told,
        [
            ("a", 210_000, (210_000, 260_000), true),
            ("b", 210_000, (210_000, 220_000), true),
            ("a", 200_000, (200_000, 259_999), false),
            ("a", 100_000, (110_000, 120_000), false),
        ]
    );
}

/// A set is counted by its coins, over every exchange it names, and "All+" by those with every
/// candle.
///
/// Mutation: count the tapes, and a set stands above the coins there are.
#[test]
fn a_set_is_counted_by_its_coins() {
    let tapes = vec![
        tape("a", "ACE", 300_000),
        tape("a", "ACE", 200_000),
        tape("b", "ACE", 100_000),
        tape("a", "ETH", 0),
    ];
    let listed = Listed::new(TapeList::unmarked(tapes));
    let whole = LookBack {
        coin: true,
        btc: true,
    };
    let mut fives = HashMap::new();
    let count = |rule: SetRule, fives: &HashMap<Start, LookBack>| {
        held_by(&rule, &listed, fives).map(|(size, _)| (size.coins, size.stretches))
    };
    let of = |exchange: &str, coin: &str, whole: bool| SetRule {
        exchanges: vec![exchange.into()],
        coin: coin.into(),
        whole,
        ..SetRule::default()
    };
    assert_eq!(count(SetRule::default(), &fives), Some((3, 4)));
    assert_eq!(count(of("a", "ac", false), &fives), Some((1, 2)));
    assert_eq!(count(of("a", "", true), &fives), None, "nobody looked yet");
    fives.insert(start_of(&listed.keys[1]), whole);
    fives.insert(
        start_of(&listed.keys[3]),
        LookBack {
            btc: false,
            ..whole
        },
    );
    assert_eq!(count(of("a", "", true), &fives), Some((1, 1)));
}

/// The line of a failed reading goes with the next good one; what an action came to stays.
///
/// Mutation: leave the failure standing, and the page tells of an error that is over.
#[test]
fn a_failed_reading_is_told_until_the_next_good_one() {
    let _locale = crate::test_locale::force("en");
    let read = || Counted {
        heads: Vec::new(),
        sizes: HashMap::new(),
        totals: HashMap::new(),
        made: HashMap::new(),
        fives: HashMap::new(),
        beyond: None,
    };
    let mut sets = SetsState::default();
    sets.take(Err(anyhow::anyhow!("no such table")));
    let (text, bad) = sets.line().expect("told");
    assert!(bad && text.contains("no such table"));
    sets.take(Ok(read()));
    assert_eq!(sets.line(), None);
    sets.said = Some(("Added".into(), false));
    sets.take(Err(anyhow::anyhow!("no such table")));
    assert!(sets.line().is_some_and(|(_, bad)| bad), "it is why");
    sets.take(Ok(read()));
    assert_eq!(sets.line(), Some(("Added", false)));
}

/// A condition is not taken for a list of tapes while what it asks about is being read.
///
/// Mutation: answer off the list that is there, and a file is written of the period before; or take
/// what is not known for nothing, and the user is told that the set is empty.
#[test]
fn a_condition_waits_for_what_it_asks_about() {
    let rule = |whole: bool, kinds: &[u8]| SetRule {
        whole,
        kinds: kinds.to_vec(),
        ..SetRule::default()
    };
    let held = |state: &TapesState, rule: &SetRule| state.rule_stretches(rule).map(|of| of.len());
    let mut state = TapesState::default();
    assert_eq!(held(&state, &rule(false, &[])), None, "nothing is read");
    let listed = Listed::new(TapeList::unmarked(vec![
        tape("a", "ACE", 100_000),
        tape("b", "ACE", 200_000),
    ]));
    state.base = Some((Arc::new(listed), false));
    assert_eq!(held(&state, &rule(false, &[])), Some(2));
    assert_eq!(held(&state, &rule(false, &[1])), None, "no badges yet");
    state.base.as_mut().unwrap().1 = true;
    assert_eq!(held(&state, &rule(false, &[1])), Some(0));
    state.unmarked = Some(moon_core::db::ReadFail::NotReady);
    assert_eq!(held(&state, &rule(false, &[1])), None, "the report failed");
    assert_eq!(held(&state, &rule(true, &[])), None, "no candles yet");
    let whole = LookBack {
        coin: true,
        btc: true,
    };
    let start = start_of(&state.base.as_ref().unwrap().0.keys[0]);
    state.tree.fives.insert(start, whole);
    assert_eq!(held(&state, &rule(true, &[])), Some(1));
    state.fives_reading = true;
    assert_eq!(held(&state, &rule(true, &[])), None, "of the list before");
    state.base_behind = true;
    assert_eq!(held(&state, &rule(false, &[])), None);
}
