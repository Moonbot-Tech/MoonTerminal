use moon_core::market::share::{Check, Origin};

use super::*;

fn found(exchange: Said<String>, clock: Said<i32>) -> Found {
    Found {
        origin: Origin::CutPiece,
        coin: "BTC".into(),
        market: "BTCUSDT".into(),
        exchange,
        clock,
        from_ms: 0,
        to_ms: 1_000,
        covered_ms: 1_000,
        prints: 1,
        mark: false,
        candles: false,
        left_out: 0,
        held_ms: None,
        check: Check::NotChecked,
    }
}

fn guess(exchange: &str) -> Said<String> {
    Said::Guess(exchange.into())
}

fn said() -> Vec<Found> {
    vec![
        found(guess("4:0"), Said::Guess(120)),
        found(Said::Known("4:0".into()), Said::Known(0)),
        found(guess("4:0"), Said::Guess(120)),
        found(Said::Unknown, Said::Guess(120)),
        found(Said::Known("2:0".into()), Said::Guess(120)),
    ]
}

/// Alike files are asked about once, and one that says it all is not asked about.
///
/// Mutation: ask by the file, and forty cuts of one chart are forty questions.
#[test]
fn alike_files_are_one_question() {
    let found = said();
    let groups = groups(found.iter().enumerate());
    let items: Vec<_> = groups.iter().map(|group| group.items.clone()).collect();
    assert_eq!(items, [vec![0, 2], vec![3], vec![4]]);
    assert!(groups[2].exchange.is_none(), "it says its exchange");
    assert!(groups[0].clock.as_ref().is_some_and(Pick::is_guess));
    assert!(!groups[1].exchange.as_ref().is_some_and(Pick::is_guess));
}

/// Every file is answered for: with what its group stands at, with nothing where it says all.
#[test]
fn a_file_is_answered_with_its_groups_word() {
    let found = said();
    let mut groups = groups(found.iter().enumerate());
    groups[0].clock.as_mut().unwrap().is = Some(180);
    let answers = answers(0..found.len(), &groups);
    let told: Vec<_> = (answers.iter())
        .map(|answer| (answer.exchange.as_deref(), answer.clock))
        .collect();
    assert_eq!(
        told,
        [
            (Some("4:0"), Some(180)),
            (None, None),
            (Some("4:0"), Some(180)),
            (None, Some(120)),
            (None, Some(120)),
        ]
    );
}

/// A better clock goes to the files it fits. The rest of their group agreed with the old one.
///
/// Mutation: give it to the whole group, and the files that were right are refused next.
#[test]
fn a_better_clock_is_taken_by_those_it_fits() {
    let found = said();
    let mut groups = groups(found.iter().enumerate());
    take(&mut groups, 0, &[2], &Better::Clock(0));
    let clock = |at: usize| groups[at].clock.as_ref().and_then(|clock| clock.is);
    assert_eq!((groups[0].items.clone(), clock(0)), (vec![0], Some(120)));
    assert_eq!((groups[1].items.clone(), clock(1)), (vec![2], Some(0)));
    take(&mut groups, 1, &[2], &Better::Exchange("2:0".into()));
    assert_eq!(groups.len(), 4, "a whole group stays one");
}
