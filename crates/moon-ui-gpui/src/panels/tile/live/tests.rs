//! Selection stays inside the caller's Ready, membership-filtered scope.

use super::{Gap, coin_market};

/// Never ask an out-of-scope active core, even if it is the only one with a catalog.
#[test]
fn one_named_coin_venue_prefers_the_available_active_core() {
    let pick = |active, carries: &[u64]| {
        coin_market([2, 3].into_iter(), active, |id| {
            assert_ne!(id, 1);
            carries.contains(&id).then(|| format!("XALPHA{id}"))
        })
    };
    assert_eq!(pick(Some(3), &[2, 3]).unwrap(), (3, "XALPHA3".into()));
    assert_eq!(pick(Some(1), &[1, 2, 3]).unwrap(), (2, "XALPHA2".into()));
    assert_eq!(pick(Some(3), &[2]).unwrap(), (2, "XALPHA2".into()));
    assert_eq!(pick(None, &[1]), Err(Gap::NoMarket));
}
