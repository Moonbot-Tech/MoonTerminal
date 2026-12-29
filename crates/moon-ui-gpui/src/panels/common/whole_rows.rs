//! Fit panel copies to whole rows and suppress footer facts crossing a clip edge.

use gpui::*;
use moon_core::config::presets::ids::is_copy;
use moon_ui::{MoonDataTable, MoonPalette, MoonVirtualListScrollHandle};

use crate::design;

mod scrollbar;
pub(crate) use scrollbar::vertical as vertical_bar;

/// Leave the unused fraction below the last complete row.
fn fitted_height(height: f32, header: f32, row: f32) -> f32 {
    header + ((height - header) / row).floor().max(1.0) * row
}

/// Only editor copies reserve a whole-row viewport. An ordinary table uses every pixel
/// of its flex slot, including a partial row immediately above the footer.
pub(crate) fn host(
    id: impl Into<SharedString>,
    empty: bool,
    message: impl IntoElement,
    palette: MoonPalette,
    block: &crate::panels::instance::BlockCx,
    scroll: Option<MoonVirtualListScrollHandle>,
    table: MoonDataTable,
) -> impl IntoElement {
    TableHost {
        id: id.into(),
        empty,
        message: message.into_any_element(),
        palette,
        copy: is_copy(&block.name),
        scroll,
        table,
    }
}

/// Bind the visible scrollbar and the table to one row position in this window.
#[derive(IntoElement)]
struct TableHost {
    id: SharedString,
    empty: bool,
    message: AnyElement,
    palette: MoonPalette,
    copy: bool,
    scroll: Option<MoonVirtualListScrollHandle>,
    table: MoonDataTable,
}

impl RenderOnce for TableHost {
    /// Keep a panel-owned position when supplied. The fallback lasts while the table is drawn
    /// and is scoped to the owning view's GPUI element path, including its copy identity.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = self.scroll.unwrap_or_else(|| {
            window
                .use_keyed_state(
                    SharedString::from(format!("{}:rows", self.id)),
                    cx,
                    |_, _| MoonVirtualListScrollHandle::new(),
                )
                .read(cx)
                .clone()
        });
        let table = self.table.track_scroll(&scroll);
        let content = if self.copy {
            Rows(table).into_any_element()
        } else {
            table.into_any_element()
        };
        super::data_table_host(self.id, self.empty, self.message, self.palette, cx, content)
            .child(vertical_bar(scroll, self.palette))
    }
}

/// The additional measuring layer belongs to copies only.
#[derive(IntoElement)]
struct Rows(MoonDataTable);

impl RenderOnce for Rows {
    /// Measure the flex slot independently of the table so rounding never feeds back into layout.
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let header = design::table_head_h(cx);
        let row = design::table_row_h(cx);
        let state = window.use_keyed_state("whole-rows", cx, |_, _| header + row);
        let height = *state.read(cx);
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let next = fitted_height(f32::from(bounds.size.height), header, row);
                        if next != height {
                            state.update(cx, |state, cx| {
                                *state = next;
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
                    .child(self.0),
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
        _bounds: Bounds<Pixels>,
        _: &mut (),
        visible: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        #[cfg(test)]
        super::tests::record_figure(_bounds, window.content_mask().bounds, *visible);
        if *visible {
            self.0.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests;
