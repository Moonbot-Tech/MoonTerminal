//! Keep the appearance page under a held pointer while the workspace changes zoom.

use gpui::*;

use super::{ScaleDrag, view::TRACK_HEIGHT};
use crate::design;

/// GPUI clamps scroll to the new viewport before prepaint. A clamped offset alone can
/// move even a bottom-aligned thumb when the two workspace header rows become one.
struct AnchoredPage {
    page: AnyElement,
    scroll: ScrollHandle,
    center_y: Pixels,
    inset: Pixels,
    half_track: Pixels,
}

impl ScaleDrag {
    /// Keep the real page in the scroll layout so its hit boxes and scrollbar share one offset.
    pub(in crate::shell::editor::pane) fn anchor(
        &self,
        page: Div,
        scroll: ScrollHandle,
        cx: &App,
    ) -> AnyElement {
        AnchoredPage {
            page: page.into_any_element(),
            scroll,
            center_y: self.center_y,
            inset: design::ui_px(cx, super::super::PAGE_INSET),
            half_track: design::ui_px(cx, TRACK_HEIGHT / 2.),
        }
        .into_any_element()
    }
}

impl IntoElement for AnchoredPage {
    type Element = Self;

    /// The anchor adds no layout node.
    fn into_element(self) -> Self {
        self
    }
}

impl Element for AnchoredPage {
    type RequestLayoutState = ();
    type PrepaintState = ();

    /// The page owns its persistent identities.
    fn id(&self) -> Option<ElementId> {
        None
    }

    /// A temporary offset has no inspector node of its own.
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    /// Keep all content measurements in the current common theme scope.
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.page.request_layout(window, cx), ())
    }

    /// Translate the whole page, including hit areas. Keep the nearest legal scroll
    /// position for release when a taller viewport no longer needs the entire offset.
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let viewport = self.scroll.bounds();
        let half = self.half_track.min(viewport.size.height / 2.);
        let top = viewport.top() + half;
        let target =
            (self.center_y / window.content_zoom()).clamp(top, (viewport.bottom() - half).max(top));
        let shift = target - (bounds.bottom() - self.inset - self.half_track);
        let offset = self.scroll.offset().y + shift;
        self.scroll.set_offset(point(
            px(0.),
            offset.clamp(-self.scroll.max_offset().y, px(0.)),
        ));
        window.with_element_offset(point(px(0.), shift), |window| {
            self.page.prepaint(window, cx)
        });
    }

    /// Paint at the positions established during prepaint.
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.page.paint(window, cx);
    }
}
