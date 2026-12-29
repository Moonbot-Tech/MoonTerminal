//! A caption identifies the pixels only while the whole subject still matches.
use super::{Identity, NoPicture};
use moon_core::feed::ExchangeId;

/// Same display coin, different quote, core, pane or DEX must all invalidate a capture.
#[test]
fn identity_compares_more_than_the_display_coin() {
    let subject = |core, market: &str, copy, dex: &str| Identity {
        chart: Some(((core, market.to_owned()), Some(copy))),
        pressed: None,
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

/// A click on a second pane must not change the first pane used for the guard comparison.
#[gpui::test]
fn inactive_press_tracks_both_panes(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    let panel = cx.new(|_| ());
    let target = ((2, "XBRAVO".to_owned()), Some(2));
    let mut live = Identity {
        chart: Some(((1, "XALPHA".to_owned()), Some(1))),
        pressed: Some(super::PressedPane {
            target: target.clone(),
            pane: Some(panel.entity_id()),
            venue: None,
        }),
        ..Default::default()
    };
    let press = live.clone();
    assert_eq!(press.subject(), Some(target));
    assert_eq!(press.verify(&live), Ok(()));
    live.chart = None;
    assert_eq!(press.verify(&live), Err(NoPicture::Stale));
    live = press.clone();
    // The pane was recycled for a different market. The original market no longer resolves.
    live.pressed.as_mut().unwrap().pane = None;
    assert_eq!(press.verify(&live), Err(NoPicture::Stale));
    assert_eq!(live.verify(&live), Err(NoPicture::Stale));
}
