//! What the preview keeps between two windows.

use moon_core::config::auto_figures::TfId;
use moon_core::config::{ScreenerCoins, WindowLayout};

use super::{Charts, DEFAULT_TF, FOUR};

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
    for charts in [
        Charts {
            four: true,
            tf: TfId::M5,
        },
        Charts {
            four: false,
            tf: TfId::H4,
        },
    ] {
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
