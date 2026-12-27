//! Chart-panel geometry and hit-testing: window coordinates to local device pixels, pane layout
//! into plot, glass, and control zones, and Y coordinate to price conversion. Numbered AddToChart
//! and Custom panels share these paths. Split from `chart.rs`.

use gpui::*;
use moon_core::figures::proj::PxPoint;
use moon_core::figures::{FigNode, Proj};
use moon_core::session::CoreId;

use super::ChartPanel;

/// Mapping between one pane's plot data coordinates (time/price) and its device pixels.
///
/// Shared by every interactive chart layer — figures place their nodes through it, news marks place
/// their gems — so a single description of "where does this moment sit on screen" serves all of them
/// and cannot drift between two copies.
pub(super) struct PaneMap {
    pub plot: moon_chart::view::Rect,
    pub epoch_ms: f64,
    pub left_rel: f32,
    pub window_ms: f32,
    pub center: f32,
    pub range: f32,
}

/// The projection every figure hit test runs through. Implementing the core trait here — rather
/// than duplicating the arithmetic in `moon-core` — keeps ONE description of where a moment sits
/// on screen: figures, news marks and warning badges all read this map.
impl Proj for PaneMap {
    fn time_at_x(&self, x: f32) -> f64 {
        let rel = self.left_rel + (x - self.plot.x) / self.plot.w.max(1.0) * self.window_ms;
        self.epoch_ms + rel as f64
    }
    fn x_of_time(&self, time_ms: f64) -> f32 {
        let rel = (time_ms - self.epoch_ms) as f32;
        self.plot.x + (rel - self.left_rel) / self.window_ms.max(1e-3) * self.plot.w
    }
    fn price_at_y(&self, y: f32) -> f64 {
        // Clamped, because this answers for a POINTER: a click cannot mean a price outside the
        // plot the user is looking at. The arithmetic itself lives once, in `price_at_rel`.
        self.price_at_rel(self.rel_y(y).clamp(0.0, 1.0))
    }
    fn y_of_price(&self, price: f64) -> f32 {
        let range = self
            .range
            .max(moon_chart::view::ChartView::min_range(self.center));
        let rel_y = 0.5 - (price as f32 - self.center) / range;
        self.plot.y + rel_y * self.plot.h
    }
}

impl PaneMap {
    /// Where a pixel sits down the plot: 0 at its top edge, 1 at its bottom, outside that beyond
    /// them.
    fn rel_y(&self, y: f32) -> f32 {
        (y - self.plot.y) / self.plot.h.max(1.0)
    }

    /// The price at a relative position down the plot. The ONE statement of the Y mapping; both
    /// readings below are this function with and without a clamp on its argument.
    fn price_at_rel(&self, rel_y: f32) -> f64 {
        (self.center + (0.5 - rel_y) * self.range) as f64
    }

    /// Node under a pixel WITHOUT clamping the price to the visible range.
    ///
    /// [`Proj::price_at_y`] clamps, which is right for a pointer. It is wrong for a point a tool
    /// DERIVES — a triangle's apex is raised as far from its base as the base is long, so any base
    /// wider than the plot is tall puts it off screen, and clamping would stick the vertex to the
    /// top of the view and make the stored figure depend on the Y zoom it was drawn at.
    pub(super) fn node_at_unclamped(&self, p: PxPoint) -> FigNode {
        FigNode {
            time_ms: self.time_at_x(p.0),
            price: self.price_at_rel(self.rel_y(p.1)),
        }
    }
}

impl ChartPanel {
    pub(super) fn chart_local(&self, pos: Point<Pixels>) -> Option<((f32, f32), bool)> {
        self.chart.chart_local_from_window_pos(pos)
    }

    /// Returns whether a left drag that misses every order line may pan the chart from inside the
    /// order-book zone.
    ///
    /// This is the current meaning of `SettingsFile.separate_control_zones`. Order gestures stay in
    /// the book on every tab; the toggle only grants this extra chart gesture inside that same
    /// rectangle. Numbered AddToChart and Custom panels, including detached ones, read the setting
    /// too — a book zone exists there the same way it does on Main. A book-only broom pane has no
    /// plot to pan, so the toggle has no say there.
    pub(super) fn chart_pan_in_book_zone(&self, cx: &App) -> bool {
        if self.orderbook_only {
            return false;
        }
        let b = self.backend.read(cx);
        b.preview
            .as_ref()
            .unwrap_or(&b.config)
            .separate_control_zones
    }

    /// Returns whether a window position lies over the order book, or over the strip reserved for
    /// it, whatever the zone setting says: the Main stack asks this to hand the WHEEL to the stack
    /// instead of zooming the chart under it. It reads the same rectangle as
    /// [`Self::control_zone_rect`], so a book-only broom pane — book across its whole width — gives
    /// the stack the wheel everywhere on it rather than only along its right edge.
    pub(crate) fn window_pos_in_glass_zone(&self, pos: Point<Pixels>) -> bool {
        let Some(((x, y), within)) = self.chart_local(pos) else {
            return false;
        };
        if !within {
            return false;
        }
        self.with_pane_rects(|rects| {
            rects.iter().any(|(_, r)| {
                if x < r.x || x > r.x + r.w || y < r.y || y > r.y + r.h {
                    return false;
                }
                // Everything from the zone's left edge rightwards, over the pane's FULL height: the
                // wheel belongs to the stack over the book, over an axis gutter beside it and over
                // the time-axis band beneath it alike. Only that left edge is a boundary here.
                x >= self.control_zone_of(*r).x
            })
        })
    }

    /// Returns whether a window position is closed to chart gestures — zoom, the open-on-Main
    /// double click, fullscreen toggling, right-button price zoom — because it belongs to trading.
    ///
    /// Two different reasons answer yes, and they are separate questions. A book-only broom pane
    /// says yes over ALL of it: there is no plot on it to pan or open, so nothing there can mean
    /// chart, and the Settings toggle has no say. An ordinary pane says yes inside its control
    /// zone, where order gestures live. Left-drag panning of the chart from inside that zone is a
    /// different question, answered by [`Self::chart_pan_in_book_zone`] on the left-press path.
    pub(crate) fn window_pos_in_control_zone(&self, pos: Point<Pixels>) -> bool {
        let Some((local, within)) = self.chart_local(pos) else {
            return false;
        };
        // On no pane at all — an empty stack slot, the gap between panes — the answer is no. Chart
        // gestures have nothing to act on there either, but claiming the point would swallow the
        // press instead of leaving it to whoever owns that space.
        // A horizontal-volume zone carved out beside the plot is not chart space, but it is not
        // trading either: a press there pans and zooms as one in the axis gutter does, whichever
        // side its readout prints at. Laid over the plot it is plain chart space, and
        // `hvol_pane_at` says so by answering `None`.
        within
            && self.pane_at_with_fallback(local).is_some()
            && self.chart_gesture_pane_at(local).is_none()
            && self.hvol_pane_at(local).is_none()
    }

    /// The pane holding a local point, from the render's published rectangles or, before the first
    /// render publishes any, the engine's current layout.
    ///
    /// `ChartInput::pane_at` answers the same question WITHOUT that fallback; every hit test in
    /// this file goes through here so the two halves of one gesture cannot disagree on a chart
    /// whose first frame has not landed.
    pub(super) fn pane_at_with_fallback(&self, pos: (f32, f32)) -> Option<usize> {
        self.with_pane_rects(|rects| local_pane_rect_at(pos.0, pos.1, rects))
            .map(|(idx, _)| idx)
    }

    /// The pane whose CHART SPACE holds this point, or `None` when the point belongs to trading —
    /// the order book, the strip reserved for it, or anywhere on a book-only broom pane — or to
    /// the horizontal-volume zone, which is neither chart nor book.
    ///
    /// The one statement of "this is chart, not book", so a gesture added later cannot get the
    /// question half right: figure drawing, figure hit testing and the chart-space order-cross gate
    /// all ask it, and each of them used to spell it out again.
    pub(super) fn chart_gesture_pane_at(&self, pos: (f32, f32)) -> Option<usize> {
        let pane = self.pane_at_with_fallback(pos)?;
        if self.orderbook_only
            || self.glass_pane_at(pos).is_some()
            || self.hvol_pane_at(pos).is_some()
        {
            return None;
        }
        Some(pane)
    }

    /// Whether this panel may show the horizontal-volume zone at all: every pane may, except a
    /// FOLLOWER of an active comparison lock — it mirrors the anchor's window and would only
    /// repeat the picture beside a narrower plot, or hold no plot at all under the broom. The
    /// follower role is read off the lock itself (`locked_y`), not off the tab's kind: a
    /// comparison tab whose lock is inactive — a vertical layout, or an anchor whose chart was
    /// closed — has no anchor to keep the zone on, and hiding it everywhere would leave a tab
    /// with the switch on and nothing shown.
    pub(super) fn hvol_allowed(&self) -> bool {
        self.is_compare_anchor || self.locked_y.is_none()
    }

    /// The horizontal-volume zone this panel lays out: the tab's effective setting (off the
    /// settings signature, already normalized) gated by [`Self::hvol_allowed`] — the one answer
    /// the engine, the input and the geometry all take.
    pub(super) fn hvol_zone_spec(&self) -> Option<moon_chart::hvol::HvolZoneSpec> {
        moon_chart::hvol::zone_spec(&self.settings_sig.chart_graphics)
            .filter(|_| self.hvol_allowed())
    }

    /// The pane whose horizontal-volume zone holds this point, or `None` when the point is not on
    /// one. A gesture there has nothing to act on: the zone is a readout, and projecting the point
    /// through the plot's time mapping would place a figure at an extrapolated off-screen time.
    /// A zone laid OVER the plot is never "on one": the strip is chart space, every point of it
    /// maps to a real time, and a figure or a drag there acts on the chart as anywhere else.
    pub(super) fn hvol_pane_at(&self, pos: (f32, f32)) -> Option<usize> {
        if self.hvol_zone_spec().is_none_or(|spec| spec.overlay) {
            return None;
        }
        let pane = self.pane_at_with_fallback(pos)?;
        let rect = self.local_pane_rect(pane)?;
        let zone = self.local_pane_areas(rect).hvol;
        (zone.w > 0.0
            && pos.0 >= zone.x
            && pos.0 <= zone.x + zone.w
            && pos.1 >= zone.y
            && pos.1 <= zone.y + zone.h)
            .then_some(pane)
    }

    /// Returns whether a position is inside any pane rectangle, including its glass/order-book zone.
    /// This method performs only the pane-bounds test; the Main-stack caller separately excludes
    /// positions for which [`Self::window_pos_in_control_zone`] is true before toggling fullscreen.
    pub(crate) fn window_pos_allows_main_stack_toggle(&self, pos: Point<Pixels>) -> bool {
        let Some(((x, y), within)) = self.chart_local(pos) else {
            return false;
        };
        if !within {
            return false;
        }
        self.with_pane_rects(|rects| local_pos_in_any_pane_rect(x, y, rects))
    }

    /// Returns whether the latest right-button gesture moved the price scale rather than clicking.
    pub(crate) fn rmb_was_moved(&self) -> bool {
        self.input.rmb_moved()
    }

    /// Run `f` over this panel's pane rectangles in device pixels.
    ///
    /// Input arrives before the first render has published `input.pane_rects` — a wheel event over
    /// a freshly opened chart — so the engine's current layout stands in for them. Borrowed rather
    /// than returned: hit testing runs on the pointer path, and the steady-state branch must not
    /// allocate a vector per event.
    fn with_pane_rects<R>(&self, f: impl FnOnce(&[(usize, moon_chart::view::Rect)]) -> R) -> R {
        if self.input.pane_rects.is_empty() {
            f(&self.chart.pane_rects())
        } else {
            f(&self.input.pane_rects)
        }
    }

    fn local_pane_rect(&self, pane: usize) -> Option<moon_chart::view::Rect> {
        self.input
            .pane_rects
            .iter()
            .find(|(idx, _)| *idx == pane)
            .map(|(_, rect)| *rect)
            .or_else(|| {
                self.chart
                    .pane_rects()
                    .into_iter()
                    .find(|(idx, _)| *idx == pane)
                    .map(|(_, rect)| rect)
            })
    }

    /// This pane's areas as the ENGINE lays them out — the same call `prepare` makes, so hit
    /// testing cannot answer for a layout that was never drawn. The copy that used to live here
    /// derived the book's width from the Order Book toggle alone and never learned about book-only
    /// broom mode, where the book takes the whole pane.
    fn local_pane_areas(&self, rect: moon_chart::view::Rect) -> crate::chartdx::PaneAreas {
        crate::chartdx::pane_layout(
            rect,
            crate::chartdx::BookLayout {
                only: self.orderbook_only,
                enabled: self.orderbook_enabled,
                width_px: self.settings_sig.chart_graphics.book_width_px,
            },
            self.time_axis_visible,
            self.price_axis_pos,
            // The same zone the engine lays out, gated by this panel's role.
            self.hvol_zone_spec(),
            self.last_ppp,
            self.pane_price_axis_width(0),
        )
    }

    /// Return the price gutter this pane is actually laid out with, in logical pixels.
    ///
    /// The gutter widens to fit measured labels, so overlays and hit tests beside it must read
    /// this rather than the `PRICE_AXIS_W` minimum.
    ///
    /// Args:
    ///     pane: Engine pane index.
    ///
    /// Returns:
    ///     The measured width, or the minimum when the pane does not exist.
    pub(super) fn pane_price_axis_width(&self, pane: usize) -> f32 {
        self.chart.with_container(|container| {
            container
                .pane(pane)
                .map_or(moon_chart::PRICE_AXIS_W, |pane| pane.price_axis_width)
        })
    }

    /// Return the width of the left strip whose wheel input scrolls an AddToChart stack.
    ///
    /// A left axis's gutter is measured. With the axis anywhere else the strip stays at its fixed
    /// width, because the measured gutter does not sit on this edge.
    ///
    /// Args:
    ///     pane: Engine pane index.
    ///
    /// Returns:
    ///     The strip width in logical pixels.
    pub(super) fn stack_scroll_strip_width(&self, pane: usize) -> f32 {
        if matches!(
            self.price_axis_pos,
            crate::persistence::chart_persist::PriceAxisPos::Left
        ) {
            self.pane_price_axis_width(pane)
        } else {
            moon_chart::PRICE_AXIS_W
        }
    }

    pub(super) fn local_plot_rect(&self, pane: usize) -> Option<moon_chart::view::Rect> {
        Some(self.local_pane_areas(self.local_pane_rect(pane)?).plot)
    }

    /// Build a pane's plot mapping, or return `None` when the pane has no valid view.
    pub(super) fn pane_map(&self, pane: usize) -> Option<PaneMap> {
        let plot = self.local_plot_rect(pane)?;
        let (epoch_ms, left_rel, window_ms, center, range) =
            self.chart.with_container(|container| {
                container.pane(pane).map(|p| {
                    let (l, w) = p.view.visible_x(plot.w);
                    (
                        p.view.epoch_ms,
                        l,
                        w,
                        p.view.render_center,
                        p.view.render_range,
                    )
                })
            })?;
        if !(range > 0.0) || window_ms <= 0.0 {
            return None;
        }
        Some(PaneMap {
            plot,
            epoch_ms,
            left_rel,
            window_ms,
            center,
            range,
        })
    }

    /// Whether this panel DRAWS an order book, which is not the same question as its Order Book
    /// toggle: broom mode draws one regardless, exactly as `ChartDataState` decides it.
    pub(super) fn orderbook_drawn(&self) -> bool {
        self.orderbook_enabled || self.orderbook_only
    }

    /// The market whose live book this panel draws, or `None` without a chart or a book.
    pub(crate) fn drawn_book(&self) -> Option<(CoreId, String)> {
        (!self.historical && self.orderbook_drawn())
            .then(|| self.active_target())
            .flatten()
    }

    /// Whether ANY order gesture may act on this panel: click placement, the bulk move clicks,
    /// the cursor hotkeys, line dragging, the cancel cross, the order menu and the Tab/Del cancel.
    ///
    /// Trading lives in the order zone, so it exists exactly when that zone does: a drawn book, or
    /// the strip reserved for a hidden one while the zone toggle is on. With the book hidden AND
    /// the toggle off there is no zone anywhere on the pane, and the pane is chart from edge to
    /// edge — the state a user picks on a detect preview so that a double click can only ever open
    /// the coin on Main, never send an order (#557). Every order route reads this one answer or
    /// the zero-width zone it implies, so a gesture added later cannot keep trading on a pane the
    /// user declared order-free.
    pub(super) fn order_gestures_allowed(&self, _cx: &App) -> bool {
        self.orderbook_drawn() || self.show_zone
    }

    pub(super) fn control_zone_rect(&self, pane: usize) -> Option<moon_chart::view::Rect> {
        Some(self.control_zone_of(self.local_pane_rect(pane)?))
    }

    /// A pane's order-control zone in device pixels, taken from the pane rectangle the caller
    /// already holds; see [`order_zone_in`] for the three answers it gives.
    pub(super) fn control_zone_of(&self, rect: moon_chart::view::Rect) -> moon_chart::view::Rect {
        let areas = self.local_pane_areas(rect);
        order_zone_in(
            rect,
            &areas,
            self.orderbook_drawn(),
            self.show_zone,
            self.settings_sig.chart_graphics.book_width_px,
        )
    }

    pub(super) fn glass_pane_at(&self, pos: (f32, f32)) -> Option<usize> {
        let pane = self.pane_at_with_fallback(pos)?;
        let zone = self.control_zone_rect(pane)?;
        // A zone of zero width is a pane with no book and no reserved strip; nothing to be inside.
        (zone.w > 0.0
            && pos.0 >= zone.x
            && pos.0 <= zone.x + zone.w
            && pos.1 >= zone.y
            && pos.1 <= zone.y + zone.h)
            .then_some(pane)
    }

    pub(super) fn price_at_pane_y(&self, pane: usize, y: f32) -> Option<f64> {
        let plot = self.local_plot_rect(pane)?;
        if plot.h <= 1.0 {
            return None;
        }
        let (center, range) = self.chart.with_container(|container| {
            container
                .pane(pane)
                .map(|pane| (pane.view.render_center, pane.view.render_range))
        })?;
        if !(range > 0.0) || !center.is_finite() {
            return None;
        }
        let rel_y = ((y - plot.y) / plot.h).clamp(0.0, 1.0);
        let price = center + (0.5 - rel_y) * range;
        (price.is_finite() && price > 0.0).then_some(price as f64)
    }
}

fn local_pos_in_any_pane_rect(x: f32, y: f32, rects: &[(usize, moon_chart::view::Rect)]) -> bool {
    local_pane_rect_at(x, y, rects).is_some()
}

/// The pane rectangle holding a point, if any.
fn local_pane_rect_at(
    x: f32,
    y: f32,
    rects: &[(usize, moon_chart::view::Rect)],
) -> Option<(usize, moon_chart::view::Rect)> {
    rects
        .iter()
        .find(|(_, r)| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
        .copied()
}

/// The order-control zone of a pane laid out as `areas`.
///
/// Three answers. The book's OWN area whenever one is drawn, so a cramped pane's narrowed book and
/// a book-only broom pane's full-width one are each exactly the zone they look like. With no book
/// but the zone toggle on, the configured width capped at half the pane is reserved at the right
/// edge, so order interaction and the boundary marker still have somewhere to live. With no book and the
/// toggle off, a ZERO-WIDTH rectangle at the right edge: no strip is reserved, and every hit test
/// that reads the zone — `glass_pane_at` first — finds nothing to be inside, which hands the whole
/// width back to chart gestures (`ChartPanel::order_gestures_allowed`).
pub(super) fn order_zone_in(
    rect: moon_chart::view::Rect,
    areas: &crate::chartdx::PaneAreas,
    book_drawn: bool,
    reserve_strip: bool,
    book_width_px: f32,
) -> moon_chart::view::Rect {
    if book_drawn {
        return areas.glass;
    }
    let w = if reserve_strip {
        moon_core::config::book_width::normalize(book_width_px).min(rect.w * 0.5)
    } else {
        0.0
    };
    moon_chart::view::Rect {
        x: rect.x + (rect.w - w).max(0.0),
        y: rect.y,
        w,
        h: areas.plot.h,
    }
}

#[cfg(test)]
mod tests;
