//! A custom order changes placement, never which group yields to a narrower strip.

use super::{Drawn, Request, controls, fit};
use crate::chrome::controls::PopupAnchor;
use gpui::{IntoElement, div};

/// Give both groups room for one complete copy. Only a later timeframe should disappear.
#[test]
fn timeframes_leave_before_drawing_or_later_icons_even_in_an_edited_row() {
    let entry = |key: &'static str, width: f32, forms: &[f32]| {
        (
            Request {
                key,
                place: key,
                count: None,
            },
            Drawn {
                narrow_menu: None,
                width,
                body: div().into_any_element(),
                folded: forms
                    .iter()
                    .map(|w| (*w, div().into_any_element()))
                    .collect(),
                anchor: PopupAnchor::new(key.into()),
            },
        )
    };
    let faces = [
        entry(controls::TIMEFRAMES, 120., &[]),
        entry(controls::FIGURES, 132., &[50., 24.]),
        entry(controls::TIMEFRAMES, 120., &[]),
        entry("chart.labels", 24., &[]),
    ];
    assert_eq!(
        fit(&faces, 408., 4., 24.),
        [Some(0), Some(0), Some(0), Some(0)]
    );
    assert_eq!(
        fit(&faces, 204., 4., 24.),
        [Some(0), Some(2), None, Some(0)]
    );
    assert_eq!(fit(&faces, 106., 4., 24.), [None, Some(1), None, Some(0)]);
    assert_eq!(fit(&faces, 52., 4., 24.), [None, Some(2), None, None]);
}
