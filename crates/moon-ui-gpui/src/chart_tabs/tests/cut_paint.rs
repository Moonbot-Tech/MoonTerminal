//! Record only the cut button's mounted paint, never a discarded width probe.

use crate::chrome::controls::ObserveBounds;
use gpui::{AnyElement, App, Bounds, Pixels, Window};
use std::cell::RefCell;

type Paints = Vec<(Bounds<Pixels>, bool)>;

thread_local! {
    static PAINTS: RefCell<Option<Paints>> = const { RefCell::new(None) };
}

/// Observe the same lit state that the mounted MoonButton received.
struct Cut(bool);

impl ObserveBounds for Cut {
    /// A replayed scene does not run this hook, so an old face cannot satisfy a new sample.
    fn record(&self, bounds: Bounds<Pixels>, w: &mut Window, _: &mut App) {
        PAINTS.with_borrow_mut(|current| {
            if let Some(paints) = current {
                paints.push((bounds.intersect(&w.content_mask().bounds), self.0));
            }
        });
    }
}

/// Preserve the widget's element id path and full hitbox.
pub(in crate::chart_tabs) fn trace(button: AnyElement, cut: bool, lit: bool) -> AnyElement {
    if cut && PAINTS.with_borrow(Option::is_some) {
        Cut(lit).track(button)
    } else {
        button
    }
}

/// Start the next interval and return every button painted since the last read.
pub(crate) fn take() -> Paints {
    PAINTS.replace(Some(Vec::new())).unwrap_or_default()
}
