//! Collect the final coordinates of every painted placement without changing its layout or hitbox.

use super::*;
use gpui::{VisualTestContext, WindowId};
use std::{cell::RefCell, collections::HashMap};

/// Two docked charts and two placements of one control have distinct anchor keys.
#[derive(Default)]
struct Paint {
    window: Option<WindowId>,
    include_inline: bool,
    watch: Option<SharedString>,
    first: Option<(WindowId, Bounds<Pixels>, Bounds<Pixels>)>,
    bounds: HashMap<SharedString, Bounds<Pixels>>,
}

thread_local! {
    /// A fixture can open several windows. Only one requested draw contributes measurements.
    static FRAME: RefCell<Paint> = RefCell::default();
}

/// Observe a requested button for pointer tests without publishing popup coordinates.
struct Inline(SharedString);

impl ObserveBounds for Inline {
    /// Wait for the final paint before handing a location to the click helper.
    fn record(&self, bounds: Bounds<Pixels>, window: &mut Window, _: &mut App) {
        record(&self.0, window, bounds);
    }
}

/// A normal draw, including the popup inventory test, has no inline observers.
pub(super) fn inspect(key: SharedString, child: AnyElement) -> AnyElement {
    if FRAME.with_borrow(|frame| frame.include_inline || frame.watch.as_ref() == Some(&key)) {
        Inline(key).track(child)
    } else {
        child
    }
}

/// Skip unmounted forms, stale prepaints and other windows sharing the same shell.
pub(super) fn record(key: &SharedString, window: &Window, bounds: Bounds<Pixels>) {
    FRAME.with_borrow_mut(|frame| {
        if frame.watch.as_ref() == Some(key) && frame.first.is_none() {
            frame.first = Some((
                window.window_handle().window_id(),
                window.content_mask().bounds,
                bounds,
            ));
        }
        if frame.window == Some(window.window_handle().window_id()) {
            frame.bounds.insert(key.clone(), bounds);
        }
    });
}

impl PopupAnchor {
    /// Capture the first actual paint and its clip during a transition that creates a window.
    /// Later cached replays carry neither debug selectors nor a fresh anchor measurement.
    pub(crate) fn first_paint(
        key: SharedString,
        open: impl FnOnce(),
    ) -> (WindowId, Bounds<Pixels>, Bounds<Pixels>) {
        FRAME.with_borrow_mut(|frame| frame.watch = Some(key));
        open();
        FRAME
            .take()
            .first
            .expect("the first frame must paint the placement")
    }

    /// Force a new paint so a replayed row cannot stand in for the one the test just installed.
    pub(crate) fn painted(view: &mut VisualTestContext) -> HashMap<SharedString, Bounds<Pixels>> {
        Self::collect(view, true)
    }

    /// Keep only the production observers for a count of the actual popup anchors.
    pub(crate) fn tracked(view: &mut VisualTestContext) -> HashMap<SharedString, Bounds<Pixels>> {
        Self::collect(view, false)
    }

    /// Match the view even when a test drives several windows with the same control names.
    fn collect(
        view: &mut VisualTestContext,
        include_inline: bool,
    ) -> HashMap<SharedString, Bounds<Pixels>> {
        view.update(|window, cx| {
            FRAME.with_borrow_mut(|frame| {
                frame.window = Some(window.window_handle().window_id());
                frame.include_inline = include_inline;
            });
            window.refresh();
            let _ = window.draw(cx);
            FRAME.take().bounds
        })
    }
}
