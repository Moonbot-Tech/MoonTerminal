//! Track the painted trigger without changing its flex geometry or intercepting input.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, SharedString, Window,
};

#[cfg(test)]
mod tests;

/// A custom placement can repeat a widget id. A native control already has a unique id,
/// and only a popup positioned outside the control reads its painted coordinates.
#[derive(Clone, Copy)]
enum Mount {
    Scoped,
    Floating,
    Inline,
}

/// Each trigger keeps its address for popup ownership, even without a paint observer.
#[derive(Clone)]
pub(crate) struct PopupAnchor {
    pub key: SharedString,
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    mount: Mount,
}

impl PopupAnchor {
    /// A measured candidate may never make it onto the row.
    pub(crate) fn new(key: SharedString) -> Self {
        Self {
            key,
            bounds: Rc::default(),
            mount: Mount::Scoped,
        }
    }

    /// The ticker menu and chart search results float outside their native rows.
    /// The tour observes its own faces independently while it is open.
    pub(super) fn for_row(key: SharedString, native: bool, control: &str) -> Self {
        use crate::chrome::lite::LiteControl;

        let mut anchor = Self::new(key);
        if native {
            anchor.mount = if control == LiteControl::Ticker.key()
                || control == LiteControl::ChartCoinSearch.key()
            {
                Mount::Floating
            } else {
                Mount::Inline
            };
        }
        anchor
    }

    /// An inline native face needs neither a placement prefix nor final coordinates.
    pub(super) fn mount(self, child: AnyElement) -> AnyElement {
        match self.mount {
            Mount::Inline => {
                #[cfg(test)]
                let child = tests::inspect(self.key, child);
                child
            }
            Mount::Scoped | Mount::Floating => self.track(child),
        }
    }
}

impl ObserveBounds for PopupAnchor {
    /// The popup lifetime still uses the full address, even for an implicit placement.
    fn scope(&self) -> Option<ElementId> {
        matches!(self.mount, Mount::Scoped).then(|| self.key.clone().into())
    }

    /// Measuring a discarded form must never move its open popup.
    fn record(&self, bounds: Bounds<Pixels>, _window: &mut Window, _: &mut App) {
        self.bounds.set(Some(bounds));
        #[cfg(test)]
        tests::record(&self.key, _window, bounds);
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
