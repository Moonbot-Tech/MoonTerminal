use moon_core::market::cut::{Bounds, Conditions};
use moon_core::market::tape_download::{Coin, CoinState, Estimate, Reason};

use super::{estimate, failures, held_back};

const GB: u64 = 1 << 30;

fn cut() -> Conditions {
    let mut by = Conditions::default();
    by.shot.down = Bounds::at_least(3.0);
    by
}

fn texts(of: &Estimate, coins: usize, by: &Conditions) -> Vec<(String, bool)> {
    let told = estimate(of, coins, by).into_iter();
    told.map(|of| (of.text, of.warns)).collect()
}

/// What is kept whole is known to fit or not. With conditions the weight is only the most it can be,
/// and an order that will take a tenth of it is not to be refused.
///
/// Mutation: hold a cut order back by its most, and a month of shots cannot be downloaded onto a disk
/// that has room for it ten times over.
#[test]
fn too_little_room_holds_back_only_what_is_sure_to_need_it() {
    let _locale = crate::test_locale::force("en");
    let of = Estimate {
        download: 12 * GB,
        is_exact: true,
        stored: 4 * GB,
        room: GB,
        ..Estimate::default()
    };
    let whole = Conditions::default();
    let why = held_back(&of, 2, &whole).expect("it does not fit");
    assert!(why.contains("3.00 GB") && why.contains("1.00 GB"), "{why}");
    assert_eq!(held_back(&of, 2, &cut()), None);
    let none = Estimate {
        room: 0,
        ..of.clone()
    };
    assert!(held_back(&none, 2, &cut()).is_some());
    // Without a word of the weight: what comes page by page has none beforehand.
    let pages = Estimate {
        pages_ms: 1,
        ..Estimate::default()
    };
    assert!(held_back(&pages, 1, &whole).is_some());
    // It is told of all the same.
    assert!(texts(&of, 2, &cut()).iter().any(|(_, warns)| *warns));
    let fits = Estimate { room: 5 * GB, ..of };
    assert_eq!(held_back(&fits, 2, &whole), None);
    assert!(texts(&fits, 2, &whole).iter().all(|(_, warns)| !warns));
}

/// A time that is in the store is said to be there, not to weigh nothing.
#[test]
fn what_is_in_the_store_is_not_downloaded_again() {
    let _locale = crate::test_locale::force("en");
    let of = Estimate {
        held: 2,
        room: GB,
        is_exact: true,
        ..Estimate::default()
    };
    let whole = Conditions::default();
    assert_eq!(held_back(&of, 2, &whole), None);
    let told = texts(&of, 2, &whole);
    assert_eq!(told.len(), 1);
    assert!(told[0].0.contains("already"), "{told:?}");
}

/// One coin the exchange does not have is told by name and holds nobody up; only such ones are no
/// order.
#[test]
fn coins_that_cannot_be_had_are_told_with_the_reason() {
    let _locale = crate::test_locale::force("en");
    let missing = vec![("NOSUCHUSDT".to_string(), Reason::NoTrades)];
    let of = Estimate {
        missing: missing.clone(),
        download: GB,
        room: 9 * GB,
        ..Estimate::default()
    };
    let whole = Conditions::default();
    assert_eq!(held_back(&of, 2, &whole), None);
    let told = texts(&of, 2, &whole);
    assert!(told[0].0.starts_with("Download"), "{told:?}");
    assert!(
        told.iter()
            .any(|(text, warns)| *warns && text.contains("NOSUCHUSDT"))
    );
    let none = Estimate {
        missing,
        ..Estimate::default()
    };
    assert!(held_back(&none, 1, &whole).is_some());
}

/// Coins that failed of one reason are one line, and the rest of a long one is behind it.
#[test]
fn failures_are_told_by_their_reasons() {
    let _locale = crate::test_locale::force("en");
    let coin = |market: String, state| Coin {
        market: market.into(),
        state,
    };
    let mut coins: Vec<Coin> = (0..9)
        .map(|n| coin(format!("C{n}USDT"), CoinState::Failed(Reason::NotYet)))
        .collect();
    coins.push(coin("AUSDT".into(), CoinState::Failed(Reason::NoTrades)));
    coins.push(coin("BUSDT".into(), CoinState::Done));
    let told = failures(&coins);
    assert_eq!(told.len(), 2);
    assert!(
        told[0].text.contains("C5USDT and 3 more"),
        "{}",
        told[0].text
    );
    assert!(
        told[0]
            .tip
            .as_ref()
            .is_some_and(|tip| tip.contains("C8USDT"))
    );
    assert!(told[1].text.contains("AUSDT") && told[1].tip.is_none());
}
