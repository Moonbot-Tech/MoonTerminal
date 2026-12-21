//! Follow the visible chart's last prepared plot in window coordinates.

use gpui::{App, Bounds, Context, Pixels, Window};
use moon_chart::price_level::PriceRows;

use super::{ExchangeBooksPanel, view};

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
    /// GPUI runs these callbacks before preparing the next GPU frame. Only a changed
    /// vertical scale or position bypasses the ordinary quarter-second market gate.
    pub(super) fn track_plot(&mut self, window: &Window, cx: &Context<Self>) {
        if self.tracking || self.dock.is_none() {
            return;
        }
        self.tracking = true;
        let panel = cx.weak_entity();
        window.on_next_frame(move |window, cx| {
            let _ = panel.update(cx, |this, cx| {
                this.tracking = false;
                if this.dock.is_none() || this.gate.defer_if_inactive() {
                    return;
                }
                let charts = this
                    .backend
                    .read(cx)
                    .preset_charts
                    .get(&this.group)
                    .and_then(|p| p.upgrade());
                let band = charts.as_ref().and_then(|charts| {
                    if this.model.columns.is_empty() {
                        return None;
                    }
                    let instrument = this.model.instrument.as_ref()?;
                    let (slot, scale, axis) =
                        charts
                            .read(cx)
                            .book_axis(instrument.chart.core, &instrument.market, cx)?;
                    Band::beside(slot, this.scroll.bounds(), axis, scale, cx)
                });
                if band != this.band
                    && let Some(charts) = &charts
                {
                    charts.update(cx, |chart, cx| {
                        chart.align_book(band.map(|b| [-b.top, -b.bottom]), cx)
                    });
                }
                if this.band != band {
                    this.band = band;
                    this.poll(cx);
                    cx.notify();
                }
                if this.model.instrument.is_some()
                    && !this.model.columns.is_empty()
                    && charts.is_some()
                {
                    this.track_plot(window, cx);
                }
            });
        });
    }

    /// A closed, parked or hidden book cannot reserve space in another panel.
    pub(super) fn stop_tracking(&mut self, cx: &mut Context<Self>) {
        if self.band.take().is_some()
            && let Some(charts) = self
                .backend
                .read(cx)
                .preset_charts
                .get(&self.group)
                .and_then(|p| p.upgrade())
        {
            charts.update(cx, |chart, cx| chart.align_book(None, cx));
        }
    }
}
