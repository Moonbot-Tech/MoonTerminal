//! A caption identifies the pixels only while the whole subject still matches.
use super::{Identity, NoPicture};
use moon_core::feed::ExchangeId;

/// Same display coin, different quote, core, pane or DEX must all invalidate a capture.
#[test]
fn identity_compares_more_than_the_display_coin() {
    let subject = |core, market: &str, copy, dex: &str| Identity {
        chart: Some(((core, market.to_owned()), Some(copy))),
        trade: None,
        venue: Some(ExchangeId::with_dex(13, dex)),
    };
    let press = subject(1, "XALPHAUSD", 1, "A");
    assert_eq!(press.verify(&press), Ok(()));
    for changed in [
        subject(2, "XALPHAUSD", 1, "A"),
        subject(1, "XALPHAEUR", 1, "A"),
        subject(1, "XALPHAUSD", 2, "A"),
        subject(1, "XALPHAUSD", 1, "B"),
        Identity::default(),
    ] {
        assert_eq!(press.verify(&changed), Err(NoPicture::Stale));
    }
}
