use std::collections::HashSet;

use super::{popup_control, strip_button_face};
use crate::chart_tabs::popup_slot::ChartPopup;
use crate::chrome::lite::LiteControl;

/// Protects closing a popup with its button: every overlay must belong to its own strip control,
/// or hiding one button would close another's popup and leave its own on screen.
#[test]
fn every_popup_belongs_to_its_own_strip_control() {
    let popups = [
        ChartPopup::Layout,
        ChartPopup::Candle,
        ChartPopup::Graphics,
        ChartPopup::History,
        ChartPopup::Labels,
        ChartPopup::AutoFigures,
        ChartPopup::Volumes,
        ChartPopup::FigStyle,
        ChartPopup::Coin,
    ];
    let owners: HashSet<_> = popups.iter().map(|p| popup_control(*p)).collect();
    assert_eq!(owners.len(), popups.len());
    assert!(owners.iter().all(|c| LiteControl::CHART_STRIP.contains(c)));
}

/// Protects the hosts' button loop, which skips a control with no face: each popup button must
/// have one, or it would silently vanish from both strips in Full mode too.
#[test]
fn every_popup_button_has_a_face() {
    for control in [
        LiteControl::ChartCandles,
        LiteControl::ChartGraphics,
        LiteControl::ChartHistory,
        LiteControl::ChartLabels,
        LiteControl::ChartAutoFigures,
        LiteControl::ChartVolumes,
    ] {
        assert!(strip_button_face(control).is_some(), "{control:?}");
    }
}
