use moon_backtest::tuner::{Missing, Note, Refused, Remark};

use super::{refusal, remarks};

/// A reason the page has words for is said in them; anything else is the library's own, quoted.
#[test]
fn a_refusal_is_said_in_the_pages_words() {
    let _locale = crate::test_locale::force("en");
    let lot = Refused::Library("MoonBacktest refused: Order below one lot (code 422)".into());
    assert!(!refusal(&lot).contains("422"));
    assert!(refusal(&Refused::Library("bad value".into())).contains("bad value"));
    assert_ne!(
        refusal(&Missing::Candles.into()),
        refusal(&Missing::WholeTape.into())
    );
    assert_ne!(
        refusal(&Missing::ContractSize.into()),
        refusal(&Missing::Quantities.into())
    );
}

/// What is true of every run is said once on the page and not per tape; the strategy's name is
/// cut off the library's remarks, and one fact told twice is one line.
#[test]
fn a_tapes_remarks_leave_out_what_is_true_of_every_run() {
    let _locale = crate::test_locale::force("en");
    let library = |text: &str| Remark::Run(Note::Library(text.into()));
    let lines = remarks(&[
        library("S1: bid and ask modelled from past trades"),
        library("Leverage reserves margin. No liquidation price for StopAboveLiq."),
        Remark::Run(Note::NoBtc),
        library("S1: missing BTC deltas, using 0"),
        library("S1: incomplete data for Delta2_Min, Delta2_Max"),
        Remark::Run(Note::ShortHistory { candles: 120 }),
    ]);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(lines.iter().all(|line| !line.contains("S1")));
    assert!(lines[1].contains("Delta2_Min, Delta2_Max"));
    assert!(
        lines[2].contains("10"),
        "120 five-minute candles are ten hours"
    );
}

/// What the library says of missing deltas and fields is said in the page's words, the two spans of the
/// exchange's delta as one fact; nothing of its English is left.
#[test]
fn the_librarys_known_remarks_are_translated() {
    let _locale = crate::test_locale::force("ru");
    let library = |text: &str| Remark::Run(Note::Library(text.into()));
    let lines = remarks(&[
        library("S1: missing exchange 1h delta, using 0"),
        library("S1: missing exchange 24h delta, using 0"),
        library("S1: CustomEMA had incomplete data"),
        library("Ignored strategy fields: MinFreeMargin"),
    ]);
    assert_eq!(lines.len(), 3, "{lines:?}");
    for english in ["missing", "using", "incomplete", "Ignored"] {
        assert!(lines.iter().all(|line| !line.contains(english)));
    }
    assert!(lines[1].contains("CustomEMA") && lines[2].contains("MinFreeMargin"));
}
