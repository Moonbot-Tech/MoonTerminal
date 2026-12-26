use moon_market_record::fetch::bulk::{Piece, Source};
use moon_market_record::venue::{Brand, MarketKind};

use super::run::tests::{DAY, START};
use super::*;

/// Why a coin failed is read back as it was, also what a later build wrote.
#[test]
fn a_reason_survives_its_file() {
    let reasons = [
        Reason::NotYet,
        Reason::NoContractSize,
        Reason::Refused("HTTP 451 \"no\"".into()),
    ];
    for reason in reasons {
        assert_eq!(Reason::read(&reason.text()), reason);
    }
    let later = "{\"Later\":1}";
    assert_eq!(Reason::read(later), Reason::Other(later.into()));
}

/// A coin with nothing to be had is missing, one the store has is held, and of a month's file only
/// the days asked for weigh in the base.
#[test]
fn an_estimate_tells_what_is_missing_and_what_is_held() {
    let period = Coverage::one((START, START + 10 * DAY - 1));
    let task = |source: Source| plan::Task {
        market: "SYN".into(),
        wanted: vec![vec![plan::Segment::Fetch(Plan {
            venue: Venue {
                brand: Brand::Gate,
                kind: MarketKind::Spot,
            },
            market: "SYN".into(),
            pieces: vec![Piece {
                from_ms: START,
                to_ms: START + 10 * DAY - 1,
                source,
            }],
        })]],
    };
    let none = task(Source::None(Cause::NoFile));
    let of = estimate_of(&none, &Coverage::none(), &period);
    assert_eq!(of.missing, [("SYN".to_string(), Reason::NoTrades)]);
    let held = plan::Task {
        market: "SYN".into(),
        wanted: vec![vec![plan::Segment::Held((START, START + 10 * DAY - 1))]],
    };
    let of = estimate_of(&held, &period, &period);
    assert_eq!((of.held, of.download, of.missing.len()), (1, 0, 0));
    let month = task(Source::File(moon_market_record::fetch::bulk::File {
        url: "month".into(),
        from_ms: START,
        to_ms: START + 30 * DAY - 1,
        bytes: Some(9_000),
    }));
    let of = estimate_of(&month, &Coverage::none(), &period);
    assert_eq!((of.download, of.stored), (9_000, 1_000));
    let half = Coverage::one((START, START + 5 * DAY - 1));
    assert_eq!(estimate_of(&month, &half, &period).stored, 500);
}
