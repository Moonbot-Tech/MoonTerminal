//! What the line under the preview prints, and when the correlation is read again.

use moon_core::market::BtcCorrelation;

use super::{BAR_MS, due_after, link_text, volume_text};

/// A figure that is not known is a dash, never a zero, and Bitcoin has no correlation to print.
#[test]
fn what_is_not_known_is_not_a_number() {
    assert_eq!(link_text(BtcCorrelation::Itself), None);
    assert_eq!(link_text(BtcCorrelation::Unknown).as_deref(), Some("—"));
    let percent = |r| link_text(BtcCorrelation::Percent(r));
    assert_eq!(percent(-41.6).as_deref(), Some("-42%"));
    assert_eq!(percent(-0.2).as_deref(), Some("0%"));
    assert_eq!(volume_text(None), "—");
    assert_eq!(volume_text(Some(0.0)), "0");
    assert_ne!(volume_text(Some(1_500.0)), "0");
}

/// Read once per closed five minutes, not at once after the close and not once a pulse; what could not
/// be told is asked for again before that.
///
/// Breakage: a due time in the past — two rings of 500 rows walked every second.
#[test]
fn the_correlation_is_read_once_a_bar() {
    let read_ms = 1_000 * BAR_MS + 60_000;
    let next = 1_001 * BAR_MS;
    for known in [BtcCorrelation::Percent(80.0), BtcCorrelation::Itself] {
        let due = due_after(known, read_ms);
        assert!(due > next && due < next + 10_000, "{due}");
        assert!(due_after(known, due) > due + BAR_MS / 2);
    }
    let again = due_after(BtcCorrelation::Unknown, read_ms);
    assert!(again > read_ms && again < next, "{again}");
}
