//! Track the painted trigger without changing its flex geometry or intercepting input.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, SharedString, Window,
};

#[cfg(test)]
mod tests;

/// Popup and fold state share the same scope. The owning row retains the anchor of the chosen face.
#[derive(Clone)]
pub(crate) struct PopupAnchor {
    pub key: SharedString,
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl PopupAnchor {
    /// A measured candidate may never make it onto the row.
    pub(crate) fn new(key: SharedString) -> Self {
        Self {
            key,
            bounds: Rc::default(),
        }
    }
}

impl ObserveBounds for PopupAnchor {
    /// Keep a child's native hitbox and its popover inside one placement-specific id path.
    fn scope(&self) -> Option<ElementId> {
        Some(self.key.clone().into())
    }

    /// Measuring a discarded form must never move its open popup.
    fn record(&self, bounds: Bounds<Pixels>, _window: &mut Window, _: &mut App) {
        self.bounds.set(Some(bounds));
        #[cfg(test)]
        tests::record(self, _window, bounds);
    }
}

/// Observe real paint positions without introducing a flex slot, hitbox or focus scope.
pub(crate) trait ObserveBounds: Sized + 'static {
    /// An editor recording an already identified widget keeps its existing scope.
    fn scope(&self) -> Option<ElementId> {
        None
    }

    /// A preview can reserve the slot without registering a covered control's hit targets.
    fn visible(&self, _: Bounds<Pixels>, _: &Window, _: &App) -> bool {
        true
    }

    /// The content mask and the trigger use the same final window coordinates.
    fn record(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App);

    /// Wrap only the chosen form. The observer remains inline in the element.
    fn track(self, child: AnyElement) -> AnyElement {
        Trigger {
            anchor: self,
            child,
        }
        .into_any_element()
    }
}

/// A non-layout identity around one full or folded control.
struct Trigger<T> {
    anchor: T,
    child: AnyElement,
}

impl<T: ObserveBounds> IntoElement for Trigger<T> {
    type Element = Self;

    /// Preserve the child's flex slot.
    fn into_element(self) -> Self {
        self
    }
}

impl<T: ObserveBounds> Element for Trigger<T> {
    type RequestLayoutState = ();
    type PrepaintState = bool;

    /// Repeated controls have identical local ids. This prefix keeps their state independent.
    fn id(&self) -> Option<ElementId> {
        self.anchor.scope()
    }

    /// Leave inspection of the control itself to its builder.
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    /// The actual trigger contributes the sole layout node.
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    /// Measurements and discarded prepaints must not move an open popup.
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let visible = self.anchor.visible(bounds, window, cx);
        if visible {
            self.child.prepaint(window, cx);
        }
        visible
    }

    /// Record the final window coordinates, including fitted gaps, zoom and scroll offsets.
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        visible: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        if *visible {
            self.child.paint(window, cx);
            self.anchor.record(bounds, window, cx);
        }
    }
}
