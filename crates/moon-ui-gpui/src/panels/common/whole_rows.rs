//! Bound a table to whole rows and suppress footer facts crossing a clip edge.

use gpui::*;
use moon_ui::{MoonDataTable, MoonPalette, MoonVirtualListScrollHandle};

use crate::design;

/// Leave the unused fraction below the last complete row.
fn fitted_height(height: f32, header: f32, row: f32) -> f32 {
    header + ((height - header) / row).floor().max(1.0) * row
}

/// Keep the existing empty state and width measurement around the fitted viewport.
pub(crate) fn host(
    id: impl Into<SharedString>,
    empty: bool,
    message: impl IntoElement,
    palette: MoonPalette,
    cx: &App,
    scroll: Option<MoonVirtualListScrollHandle>,
    table: MoonDataTable,
) -> impl IntoElement {
    super::data_table_host(id, empty, message, palette, cx, Rows { table, scroll })
}

/// Keep the user's scroll handle, including the keyboard-controlled Orders list.
#[derive(IntoElement)]
struct Rows {
    table: MoonDataTable,
    scroll: Option<MoonVirtualListScrollHandle>,
}

impl RenderOnce for Rows {
    /// Measure the flex slot independently of the table so rounding never feeds back into layout.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let header = design::table_head_h(cx);
        let row = design::table_row_h(cx);
        let state = window.use_keyed_state("whole-rows", cx, |_, _| {
            (header + row, MoonVirtualListScrollHandle::new())
        });
        let (height, fallback) = state.read(cx);
        let height = *height;
        let scroll = self.scroll.unwrap_or_else(|| fallback.clone());
        let table = self.table.track_scroll(&scroll);
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let next = fitted_height(f32::from(bounds.size.height), header, row);
                        let base = scroll.0.borrow().base_handle.clone();
                        let offset = base.offset();
                        let top = px((f32::from(offset.y) / row).round() * row);
                        if top != offset.y {
                            base.set_offset(point(offset.x, top));
                        }
                        if next != height {
                            state.update(cx, |state, cx| {
                                state.0 = next;
                                cx.notify();
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .w_full()
                    .h(px(height))
                    .flex_none()
                    .debug_selector(|| "whole-table".into())
                    .child(table),
            )
    }
}

/// A fact has its natural width. Flex overflow drops the entire fact at the clip edge.
pub(crate) fn figure(child: impl IntoElement) -> impl IntoElement {
    Figure(child.into_any_element())
}

/// A layout-transparent boundary around a non-shrinking footer item.
struct Figure(AnyElement);

impl IntoElement for Figure {
    type Element = Self;

    /// Preserve the child's layout instead of introducing a flex container.
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Figure {
    type RequestLayoutState = ();
    type PrepaintState = bool;

    /// The child owns its GPUI identity.
    fn id(&self) -> Option<ElementId> {
        None
    }

    /// The wrapper adds no interactive surface.
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    /// Keep the full natural width even if only part would be visible.
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.0.request_layout(window, cx), ())
    }

    /// A hidden figure must not install a partial tooltip or hit target.
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let clip = window.content_mask().bounds;
        let visible = bounds.left() >= clip.left() && bounds.right() <= clip.right();
        if visible {
            self.0.prepaint(window, cx);
        }
        visible
    }

    /// Only fully visible facts entered prepaint.
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        visible: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        if *visible {
            self.0.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests;
