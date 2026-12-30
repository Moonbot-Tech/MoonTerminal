//! A large tool group can have more than one compact presentation.

use super::Slot;
use crate::chrome::controls::{Drawn, PopupAnchor};
use gpui::{IntoElement, div, px};

/// Never skip a fitting middle form or round a partial device pixel down into a clipped button.
#[test]
fn narrow_slots_try_each_form_before_overflow() {
    let control = Drawn {
        narrow_menu: None,
        width: 170.25,
        body: div().into_any_element(),
        folded: vec![
            (96.25, div().into_any_element()),
            (30., div().into_any_element()),
        ],
        anchor: PopupAnchor::new("tools".into()),
    };
    assert_eq!(Slot::form(&control, px(171.), 1.), Some((0, px(171.))));
    assert_eq!(Slot::form(&control, px(96.5), 2.), Some((1, px(96.5))));
    assert_eq!(Slot::form(&control, px(96.5), 1.), Some((2, px(30.))));
    assert_eq!(Slot::form(&control, px(30.), 2.), Some((2, px(30.))));
    assert_eq!(Slot::form(&control, px(29.), 1.), None);
}

/// The last alternative can be wider than a compact middle form. At a fractional
/// display scale the middle form and its neighbour still fit before the More cutoff.
#[test]
fn single_line_uses_the_smallest_form_even_when_it_is_not_last() {
    let control = |width, forms: &[f32]| Drawn {
        narrow_menu: None,
        width,
        body: div().into_any_element(),
        folded: forms
            .iter()
            .map(|&w| (w, div().into_any_element()))
            .collect(),
        anchor: PopupAnchor::new("tools".into()),
    };
    let faces = [control(120., &[31., 40.]), control(24., &[])];
    // At 125% zoom the first form occupies 39 device pixels and the second 30.
    assert_eq!(
        Slot::single_line(&faces, px(59.2), px(4.), 1.25, px(20.)),
        [(1, px(31.2)), (0, px(24.))]
    );
    assert_eq!(
        Slot::single_line(&faces, px(58.4), px(4.), 1.25, px(20.)),
        [(1, px(31.2))]
    );
}
