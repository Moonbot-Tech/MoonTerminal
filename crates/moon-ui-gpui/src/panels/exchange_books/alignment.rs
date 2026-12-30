//! Follow the visible chart's last prepared plot in window coordinates.

use gpui::{App, Bounds, Context, Pixels, Window};
use moon_chart::price_level::PriceRows;

use super::{ExchangeBooksPanel, view};

/// Release the exact strip that granted the inset, even if the group has since replaced it.
pub(super) struct ReleaseInset {
    owner: gpui::EntityId,
    release: Box<dyn FnOnce(&mut App)>,
}

/// Device coordinates from the chart, plus the offset of the sibling GPUI content.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Band {
    pub(super) axis: PriceRows,
    pub(super) scale: f32,
    pub(super) min_row_px: f32,
    pub(super) top: f32,
    pub(super) bottom: f32,
}

impl Band {
    /// Reserve chrome only for horizontally separate panels with a common vertical span.
    pub(super) fn beside(
        slot: Bounds<Pixels>,
        strip: Bounds<Pixels>,
        axis: PriceRows,
        scale: f32,
        cx: &App,
    ) -> Option<Self> {
        if strip.is_empty()
            || (slot.right() > strip.left() && strip.right() > slot.left())
            || slot.bottom() <= strip.top()
            || strip.bottom() <= slot.top()
        {
            return None;
        }
        let top =
            axis.top / scale - f32::from(strip.top()) - crate::design::ui_value(cx, view::HEADER_H);
        let bottom = f32::from(strip.bottom())
            - axis.bottom / scale
            - crate::design::ui_value(cx, moon_ui::MOON_SCROLLBAR_TRACK);
        if (axis.bottom - axis.top) / scale <= (-top).max(0.) + (-bottom).max(0.) + view::ROW_H {
            return None;
        }
        Some(Self {
            axis,
            scale,
            top,
            bottom,
            min_row_px: crate::design::ui_value(cx, view::ROW_H) * scale,
        })
    }

    /// The price interval of the full plot, without the time axis or tab strip.
    pub(super) fn range(self) -> (f64, f64) {
        (
            self.axis.price_at(self.axis.bottom),
            self.axis.price_at(self.axis.top),
        )
    }

    /// Project first, then convert the device row into the book's local content coordinates.
    pub(super) fn y(self, price: f64) -> f32 {
        (self.axis.row(price as f32, f32::MAX) - self.axis.top) / self.scale
    }
}

impl ExchangeBooksPanel {
    /// A hidden chooser has no plot on which to place orders.
    pub(super) fn current_band(&self, source: &super::source::Source) -> Option<Band> {
        self.model.visible().next()?;
        source.band
    }

    /// Read the prepared axis once after layout. A changed band triggers another render,
    /// while an idle plot must never request the next frame from its own callback.
    pub(super) fn track_plot(&mut self, window: &Window, cx: &Context<Self>) {
        if self.tracking || (self.dock.is_none() && self.preview.is_none()) {
            return;
        }
        self.tracking = true;
        let panel = cx.weak_entity();
        window.on_next_frame(move |_, cx| {
            let _ = panel.update(cx, |this, cx| {
                this.tracking = false;
                if !this.gate.defer_if_inactive() {
                    let source = this.source(cx);
                    if this.source_changed(&source) || this.current_band(&source) != this.band {
                        this.poll(cx);
                    }
                }
            });
        });
    }

    /// Retained GPU frames can move the axis without redrawing this panel. The existing
    /// market timer also samples it so an isolated pan or zoom cannot leave a stale scale.
    pub(super) fn sync_plot(
        &mut self,
        source: &super::source::Source,
        cx: &mut Context<Self>,
    ) -> bool {
        // A scene may read the painted axis of a borrowed chart, never move its plot.
        if self.preview.is_some() {
            let band = self.current_band(source);
            return std::mem::replace(&mut self.band, band) != band;
        }
        if self.dock.is_none() {
            return false;
        }
        let band = self.current_band(source);
        let charts = source.host.as_ref();
        if self.band == band
            && (band.is_none()
                || self.release_inset.as_ref().map(|r| r.owner)
                    == source.host.as_ref().map(|view| view.entity_id()))
        {
            return false;
        }
        if let (Some(band), Some(charts)) = (band, charts) {
            let book = cx.entity_id();
            self.reserve_inset(
                band,
                charts,
                move |tabs, gaps, cx| tabs.align_book(book, gaps, cx),
                cx,
            );
        } else {
            self.stop_tracking(cx);
        }
        true
    }

    /// Keep a weak owner so the book never extends the chart's lifetime.
    pub(super) fn reserve_inset<T: 'static>(
        &mut self,
        band: Band,
        charts: &gpui::Entity<T>,
        align: impl Fn(&mut T, Option<[f32; 2]>, &mut Context<T>) + 'static,
        cx: &mut App,
    ) {
        if self
            .release_inset
            .as_ref()
            .is_some_and(|r| r.owner != charts.entity_id())
        {
            self.stop_tracking(cx);
        }
        self.band = Some(band);
        charts.update(cx, |chart, cx| {
            align(chart, Some([-band.top, -band.bottom]), cx)
        });
        let owner = charts.downgrade();
        self.release_inset = Some(ReleaseInset {
            owner: charts.entity_id(),
            release: Box::new(move |app| {
                let _ = owner.update(app, |chart, cx| align(chart, None, cx));
            }),
        });
    }

    /// A closed, parked or released book cannot reserve space in another panel.
    pub(super) fn stop_tracking(&mut self, cx: &mut App) {
        self.band = None;
        if let Some(release) = self.release_inset.take() {
            (release.release)(cx);
        }
    }
}
