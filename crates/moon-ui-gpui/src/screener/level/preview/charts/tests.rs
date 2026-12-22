//! What the preview keeps between two windows.

use moon_core::config::auto_figures::TfId;
use moon_core::config::{ScreenerCoins, WindowLayout};

use super::{Charts, DEFAULT_TF, FOUR, four_timeframes, set_four_timeframe};

/// A layout that holds `coins`.
fn layout(coins: ScreenerCoins) -> WindowLayout {
    let mut layout = WindowLayout::default();
    layout.screener_coins = Some(Box::new(coins));
    layout
}

/// The charts come back as they were left, and the one chart's timeframe outlives the four.
///
/// Mutation: store the timeframe only while one chart is shown, and a trader who looked at four for a
/// moment finds an hour where he had set five minutes.
#[test]
fn the_charts_come_back_as_they_were_left() {
    for (four, tf) in [(true, TfId::M5), (false, TfId::H4)] {
        let charts = Charts {
            four,
            tf,
            of_four: FOUR,
        };
        let mut coins = ScreenerCoins::default();
        charts.store(&mut coins);
        assert_eq!(Charts::saved(&layout(coins)), charts);
    }
}

/// Nothing stored, and a key of no timeframe a cell can show — the grid's `auto` among them — are the
/// preview as shipped: one chart on an hour.
#[test]
fn an_unknown_timeframe_is_the_shipped_one() {
    let shipped = Charts {
        four: false,
        tf: DEFAULT_TF,
        of_four: FOUR,
    };
    assert_eq!(Charts::saved(&WindowLayout::default()), shipped);
    for key in ["auto", "7", ""] {
        let coins = ScreenerCoins {
            timeframe: Some(key.into()),
            ..ScreenerCoins::default()
        };
        assert_eq!(Charts::saved(&layout(coins)), shipped, "{key}");
    }
    assert_eq!(shipped.timeframes(), [DEFAULT_TF]);
    let four = Charts {
        four: true,
        ..shipped
    };
    assert_eq!(four.timeframes(), FOUR);
}

/// The four are the trader's: a timeframe put on one chart is kept, and one that another chart has
/// changes places with it. Switching between one chart and four leaves them alone.
///
/// Breakage: the same timeframe on two charts; the header's switch writing the shipped four over the
/// chosen ones.
#[test]
fn the_four_are_chosen_and_never_shown_twice() {
    let mut layout = WindowLayout::default();
    set_four_timeframe(&mut layout, 0, TfId::H4);
    assert_eq!(
        four_timeframes(&layout),
        [TfId::H4, TfId::M5, TfId::M15, TfId::H1]
    );
    set_four_timeframe(&mut layout, 3, TfId::H4);
    let chosen = [TfId::H1, TfId::M5, TfId::M15, TfId::H4];
    assert_eq!(four_timeframes(&layout), chosen);
    let charts = Charts::saved(&layout);
    charts.store(layout.screener_coins.as_mut().expect("chosen above"));
    assert_eq!(four_timeframes(&layout), chosen);
}

/// Four that are not four different timeframes a cell can show are the shipped four.
#[test]
fn a_broken_four_are_the_shipped_ones() {
    for keys in [
        &["1", "5", "15"][..],
        &["1", "5", "15", "7"],
        &["1", "5", "15", "5"],
        &[],
    ] {
        let coins = ScreenerCoins {
            four_timeframes: Some(keys.iter().map(|key| key.to_string()).collect()),
            ..ScreenerCoins::default()
        };
        assert_eq!(four_timeframes(&layout(coins)), FOUR, "{keys:?}");
    }
}
