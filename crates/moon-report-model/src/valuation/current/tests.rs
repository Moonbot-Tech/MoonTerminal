//! Unit checks for the persisted valuation mode.

use super::ValuationMode;

/// Persisted historical and current codes must decode to their original modes.
///
/// Breakage: changing only `ValuationMode::code` or `from_code` would make a saved layout restore a
/// different mode or silently fall back to historical valuation.
#[test]
fn a_mode_code_round_trips() {
    for mode in [ValuationMode::Historical, ValuationMode::Current] {
        assert_eq!(ValuationMode::from_code(mode.code()), Some(mode));
    }
    assert_eq!(ValuationMode::from_code("usdt"), None);
}
