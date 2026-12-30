//! Fade partial rows in editor layouts and suppress footer facts crossing a clip edge.

use gpui::*;
use moon_ui::{MoonDataTable, MoonPalette, MoonVirtualListScrollHandle};

use crate::panels::instance::{BlockCx, PanelSubscription as _};
use crate::{Backend, design, shell::editor::gate};

mod scrollbar;
pub(crate) use scrollbar::vertical as vertical_bar;

/// A detached panel keeps its owning group. Standalone tools have no block name.
pub(crate) fn host(
    id: impl Into<SharedString>,
    empty: bool,
    message: impl IntoElement,
    palette: MoonPalette,
    (backend, block): (&Entity<Backend>, &BlockCx),
    scroll: Option<MoonVirtualListScrollHandle>,
    table: MoonDataTable,
) -> impl IntoElement {
    TableHost {
        id: id.into(),
        empty,
        message: message.into_any_element(),
        palette,
        owner: (!block.name.is_empty()).then(|| (backend.clone(), block.group.clone())),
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
    owner: Option<(Entity<Backend>, String)>,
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
        #[cfg(test)]
        if tests::viewport::bare() {
            return super::data_table_host(
                self.id,
                self.empty,
                self.message,
                self.palette,
                cx,
                table,
            );
        }
        let mut host =
            super::data_table_host(self.id, self.empty, self.message, self.palette, cx, table);
        if let Some((backend, group)) = self.owner {
            let b = backend.read(cx);
            let editing = gate::is_edited(b, window.window_handle());
            let marked = b.editor_chart_layout(&group);
            // A cached dock tab with unchanged data needs a wake on engine transitions.
            // Only use the previous mark for invalidation. Render from the live mark above.
            window.use_keyed_state("table-engine", cx, |_, cx| {
                cx.observe(&backend, move |previous, backend, cx| {
                    let next = backend.read(cx).editor_chart_layout(&group);
                    if std::mem::replace(previous, next) != next {
                        cx.notify();
                    }
                })
                .until_release(cx);
                marked
            });
            if (editing || marked) && !self.empty {
                host = host.child(fade(scroll.clone(), self.palette));
            }
        }
        host.child(vertical_bar(scroll, self.palette))
    }
}

/// Paint after the rows and before the vertical thumb. A canvas registers no hitbox.
fn fade(scroll: MoonVirtualListScrollHandle, palette: MoonPalette) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |slot, (), window, cx| {
            if let Some(strip) = partial_row(&scroll, slot, design::table_row_h(cx)) {
                // MoonVirtualList paints shell_high over the table body in every skin.
                let surface = palette.shell_high;
                let band =
                    design::facet_band(design::moon_alpha(surface, 0.), design::moon(surface));
                window.paint_quad(fill(strip, band));
                #[cfg(test)]
                tests::viewport::record_fade(strip);
            }
        },
    )
    .absolute()
    .inset_0()
}

/// MoonUI's list already excludes the header and any horizontal track. Include the
/// fractional offset of the first row when finding the top of the last one.
fn partial_row(
    scroll: &MoonVirtualListScrollHandle,
    slot: Bounds<Pixels>,
    row: f32,
) -> Option<Bounds<Pixels>> {
    // The list distinguishes an unscrollable viewport from one at its last row.
    if scroll.is_scrolled_to_end() != Some(false) {
        return None;
    }
    let handle = &scroll.0.borrow().base_handle;
    let offset = -handle.offset().y;
    let rows = handle.bounds();
    if rows.is_empty() {
        return None;
    }
    let visible = f32::from(rows.size.height + offset).rem_euclid(row);
    if visible == 0. || row - visible <= 2. {
        return None;
    }
    let top = (rows.bottom() - px(visible)).max(rows.top());
    Some(Bounds::from_corners(
        point(slot.left(), top),
        point(slot.right(), rows.bottom()),
    ))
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

#[cfg(test)]
pub(in crate::panels) use tests::viewport::observe;
