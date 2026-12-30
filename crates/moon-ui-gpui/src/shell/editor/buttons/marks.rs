//! Hit-test the live controls without giving them a second layout or an input handler.

mod tooltip;

use std::{cell::RefCell, rc::Rc};

use gpui::*;
use moon_core::config::presets::sections::bars::{BarId, PlaceId};
use moon_ui::{MoonPalette, MoonPopover, MoonPopoverPlacement, h_flex, v_flex};

use super::{LiteView, label};
use crate::{
    chrome::controls::{ControlHost, Drawn, ObserveBounds, editor_command},
    design,
    problem_report::covers,
};

/// The shelf and the menu have different click semantics from a permanent placement.
#[derive(Clone)]
pub(super) enum Hit {
    Button(PlaceId),
    Folded(PlaceId),
    More(SharedString, Rc<[PlaceId]>),
    Lane(BarId),
    Window,
    Scroll(ScrollHandle),
}

/// A single editor can contain several chart strips that display the same placement.
#[derive(Default)]
pub(super) struct Frame {
    pub spots: Vec<(Hit, Bounds<Pixels>)>,
    selected: Option<PlaceId>,
    owner: Option<WeakEntity<super::Editor>>,
    open: Option<SharedString>,
    hover: Option<tooltip::Hover>,
    scroll: ScrollHandle,
    #[cfg(test)]
    highlighted: Vec<SharedString>,
    #[cfg(test)]
    outline: Option<Bounds<Pixels>>,
}

impl Frame {
    /// A floating workspace owns its entire rectangle. A gap in its controls cannot
    /// be a click, a wheel event or a drop on a covered row in the main dock.
    pub(super) fn foreground(&self, pos: Point<Pixels>) -> &[(Hit, Bounds<Pixels>)] {
        let start = self
            .spots
            .iter()
            .rposition(|(hit, rect)| matches!(hit, Hit::Window) && rect.contains(&pos))
            .map_or(0, |i| i + 1);
        &self.spots[start..]
    }
}

/// No references to the owning window or editor are retained by a placement.
#[derive(Clone, Default)]
pub(crate) struct Tracking(pub(super) Rc<RefCell<Frame>>, Option<PlaceId>);

impl std::fmt::Debug for Tracking {
    /// Avoid exposing labels or a live GPUI scroll handle in the diagnostics.
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("Tracking")
            .field("hits", &self.0.borrow().spots.len())
            .finish()
    }
}

/// Installed on the chosen form only. A compacted control has one rectangle, even after a refit.
struct Mark(Tracking, Hit);

impl ObserveBounds for Mark {
    /// Record the visible part only. Scrolled-out panel members cannot cover their neighbours.
    fn record(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let visible = bounds.intersect(&window.content_mask().bounds);
        if visible.size.width <= px(0.) || visible.size.height <= px(0.) {
            return;
        }
        let mut frame = self.0.0.borrow_mut();
        let selected = frame.selected.as_ref().is_some_and(|id| match &self.1 {
            Hit::Button(place) | Hit::Folded(place) => place == id,
            Hit::More(_, ids) => ids.contains(id),
            _ => false,
        });
        if selected {
            #[cfg(test)]
            if let Hit::More(host, _) = &self.1 {
                frame.highlighted.push(host.clone());
            }
            let pad = point(design::ui_px(cx, 7.), design::ui_px(cx, 3.));
            let outline = Bounds::new(
                bounds.origin - pad,
                size(
                    bounds.size.width + pad.x * 2.,
                    bounds.size.height + pad.y * 2.,
                ),
            )
            .intersect(&window.content_mask().bounds);
            #[cfg(test)]
            {
                frame.outline = Some(outline);
            }
            window.paint_quad(quad(
                outline,
                design::ui_px(cx, 6.),
                transparent_black(),
                design::ui_px(cx, 2.),
                rgb(MoonPalette::active(cx).accent),
                BorderStyle::default(),
            ));
        }
        frame.spots.push((self.1.clone(), visible));
    }
}

impl Tracking {
    /// A draft may override or mask a definition without publishing it to any other window.
    pub(in crate::shell::editor) fn bind(&self, editor: &Entity<super::Editor>) {
        self.0.borrow_mut().owner = Some(editor.downgrade());
    }

    /// The side panel, folded menu and actual row use the same local definition.
    pub(crate) fn definition(
        &self,
        link: moon_core::config::presets::library::LibraryId,
        cx: &App,
    ) -> Option<moon_core::config::presets::library::Button> {
        let owner = self.0.borrow().owner.as_ref()?.upgrade()?;
        owner.read(cx).own_button(link, cx).cloned()
    }

    /// Called by the first painted listener, before the header and every panel.
    pub(in crate::shell::editor) fn begin_frame(&self) {
        self.0.borrow_mut().spots.clear();
        #[cfg(test)]
        {
            let mut f = self.0.borrow_mut();
            f.highlighted.clear();
            f.outline = None;
        }
    }

    /// The inspector persists across repaint and follows a moved placement.
    pub(in crate::shell::editor) fn selected(&self) -> Option<PlaceId> {
        self.0.borrow().selected.clone()
    }

    /// A block selection replaces the placement inspector, even if no block was selected before.
    pub(in crate::shell::editor) fn clear_selection(&self) -> bool {
        self.0.borrow_mut().selected.take().is_some()
    }

    /// Closing a controlled popup does not change any live control's focus or state.
    pub(in crate::shell::editor) fn dismiss(&self) -> bool {
        let mut frame = self.0.borrow_mut();
        frame.hover = None;
        frame.open.take().is_some()
    }

    /// A choice made in More must remain marked on its closed trigger.
    pub(super) fn choose(&self, id: PlaceId) {
        let mut frame = self.0.borrow_mut();
        frame.selected = Some(id);
        frame.open = None;
        frame.hover = None;
    }

    /// One menu per editor, even when two chart hosts share a row.
    pub(super) fn toggle(&self, host: SharedString) {
        let mut frame = self.0.borrow_mut();
        frame.hover = None;
        frame.open = (frame.open.as_ref() != Some(&host)).then_some(host);
        frame.scroll.set_offset(Point::default());
    }

    /// Paint this boundary after the covered dock but before the floating dock's children.
    pub(in crate::shell::editor) fn floating(&self, chrome: Div) -> AnyElement {
        Mark(self.clone(), Hit::Window).track(chrome.into_any_element())
    }

    /// Keep a full-width drop destination even when every member is absent.
    pub(crate) fn lane(&self, id: BarId, child: AnyElement) -> AnyElement {
        Mark(self.clone(), Hit::Lane(id)).track(child)
    }

    /// Keep gesture state local to the preview so Escape restores the next frame immediately.
    pub(in crate::shell::editor) fn carrying(&self, place: Option<&PlaceId>) -> Self {
        Self(self.0.clone(), place.cloned())
    }

    /// The visible control supplies its own size, including a strip of several sizes or sells.
    pub(crate) fn button(&self, id: &str, child: AnyElement) -> AnyElement {
        let child = if self.1.as_ref().is_some_and(|place| place.as_str() == id) {
            div()
                .flex_none()
                .opacity(0.30)
                .debug_selector(|| "editor-moving-member".into())
                .child(child)
                .into_any_element()
        } else {
            child
        };
        Mark(self.clone(), Hit::Button(PlaceId(id.into()))).track(child)
    }

    /// A panel may wrap onto several lines. Scroll the container, never the trading inputs.
    pub(crate) fn scrollable(&self, scroll: &ScrollHandle, child: AnyElement) -> AnyElement {
        Mark(self.clone(), Hit::Scroll(scroll.clone())).track(child)
    }

    /// The shield blocks wheel input on the scene. The list alone may consume its vertical delta.
    pub(in crate::shell::editor) fn wheel(
        &self,
        event: &ScrollWheelEvent,
        window: &Window,
    ) -> bool {
        let frame = self.0.borrow();
        for (hit, bounds) in frame.foreground(event.position).iter().rev() {
            if let Hit::Scroll(scroll) = hit
                && bounds.contains(&event.position)
            {
                let delta = event.delta.pixel_delta(window.line_height());
                scroll.set_offset(point(px(0.), scroll.offset().y + delta.y));
                return true;
            }
        }
        false
    }

    /// The editor keeps command faces and their tooltips. Selecting any member stays local.
    pub(crate) fn more(
        &self,
        lite: &LiteView,
        host: impl Into<SharedString>,
        ids: Vec<PlaceId>,
        trigger: impl IntoElement,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let host = host.into();
        let ids: Rc<[PlaceId]> = ids.into();
        let trigger = Mark(self.clone(), Hit::More(host.clone(), ids.clone()))
            .track(trigger.into_any_element());
        let frame = self.0.borrow();
        let open = frame.open.as_ref() == Some(&host);
        let room = Drawn::overflow_height(window.viewport_size().height, cx);
        let mut list = v_flex()
            .id("edit-folded")
            .debug_selector(|| "editor-folded-list".into())
            .w_full()
            .max_h(design::ui_px(cx, 280.).min(room))
            .overflow_y_scroll()
            .track_scroll(&frame.scroll);
        let width = design::ui_value(cx, 254.);
        let inset = design::ui_px(cx, 8.);
        if open {
            let p = MoonPalette::active(cx);
            let owner = frame.owner.as_ref().and_then(WeakEntity::upgrade);
            let editor = owner.as_ref().map(|e| e.read(cx));
            for id in ids.iter() {
                let Some((row, item)) = lite.placements().find(id) else {
                    continue;
                };
                let command = editor.and_then(|editor| {
                    item.library_id()?;
                    let target = ControlHost {
                        window: editor.window,
                        group: &editor.group,
                        row,
                        host: &host,
                        place: id.as_str(),
                        count: None,
                        tab: None,
                    };
                    editor_command(
                        &target,
                        lite,
                        &editor.backend,
                        width - 2. * inset.as_f32(),
                        cx,
                    )
                });
                let mut tip = None;
                let content = if let Some((face, text)) = command {
                    if frame.hover.as_ref().is_some_and(|hover| hover.ready(id)) {
                        tip = Some(tooltip::tip(text));
                    }
                    face
                } else {
                    let text =
                        editor.map_or_else(|| label(item.key()), |e| e.button_title(item, cx));
                    covers::covered_if(
                        item.library_id().is_some(),
                        div().min_w_0().truncate().child(text),
                    )
                    .into_any_element()
                };
                let body = h_flex()
                    .relative()
                    .w_full()
                    .flex_none()
                    .items_center()
                    .opacity(if self.1.as_ref() == Some(id) {
                        0.30
                    } else {
                        1.
                    })
                    .h(design::ui_px(cx, 32.))
                    .px(inset)
                    .text_size(design::t_body(cx))
                    .text_color(rgb(p.text))
                    .debug_selector(|| format!("editor-more-{}", id.as_str()))
                    .child(content)
                    .children(tip);
                list = list.child(
                    Mark(self.clone(), Hit::Folded(id.clone())).track(body.into_any_element()),
                );
            }
        }
        let body = self.scrollable(&frame.scroll, list.into_any_element());
        MoonPopover::new(SharedString::from(format!("editor-folded-{host}")))
            .placement(MoonPopoverPlacement::BottomEnd)
            .open(open)
            .close_on_content_click(false)
            .overlay_closable(false)
            .trigger(trigger)
            .content_width(width)
            .content(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
