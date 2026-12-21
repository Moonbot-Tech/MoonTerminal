//! The exchange list of the settings popup.

use moon_core::config::WindowLayout;
use moon_core::feed::ExchangeId;

use super::{listed_exchanges, tick_exchange};

/// Two cores on one exchange are one line, and two exchanges sharing a caption stay two.
#[test]
fn the_list_has_one_line_per_exchange() {
    let futures = ExchangeId::new(4);
    let (one, other) = (
        ExchangeId::with_dex(13, "xyz"),
        ExchangeId::with_dex(13, "flx"),
    );
    let listed = listed_exchanges(
        [
            (one, "Dex"),
            (futures, "Binance Futures"),
            (other, "Dex"),
            (futures, "Binance Futures"),
        ]
        .into_iter()
        .map(|(id, label)| (id, label.to_string())),
    );
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0].0, futures);
}

/// Editing one tick keeps the others, those of exchanges that are away included: writing back only
/// the exchanges on screen would forget a tick each time a core was offline.
#[test]
fn a_tick_leaves_the_others_alone() {
    let mut layout = WindowLayout::default();
    tick_exchange(&mut layout, "9:0", true);
    tick_exchange(&mut layout, "4:0", true);
    tick_exchange(&mut layout, "4:0", true);
    assert_eq!(
        layout.screener_open_exchanges.as_deref(),
        Some(["9:0".to_string(), "4:0".to_string()].as_slice())
    );
    tick_exchange(&mut layout, "4:0", false);
    assert_eq!(
        layout.screener_open_exchanges.as_deref(),
        Some(["9:0".to_string()].as_slice())
    );
}
