//! Only armed canvas passes contribute anonymous rectangles to the window's frame union.

use crate::chartdx::{ChartEngine, PRIO_BUY, PRIO_SELL_SIZE, PlacedLabel};
use crate::problem_report::covers::{self, Alias, Kind};
use gpui::{Bounds, GpuCanvasTextContext, Pixels, Window, WindowId, point, size};
use moon_core::config::{ChartLabelField as Field, CursorLabel};

/// The production renderer never retains the text behind a plate.
#[derive(Default)]
pub(in crate::chartdx) struct ReportText {
    window: Option<WindowId>,
    requested: bool,
    runs: Vec<(Bounds<Pixels>, Kind)>,
    #[cfg(test)]
    probe: Option<Vec<tests::Run>>,
}

impl ChartEngine {
    /// Bind the driver to its actual owner before GPUI processes the canvases in this scene.
    pub(crate) fn report_text(&self, window: &Window) {
        if covers::active() {
            self.state.borrow_mut().report_text.window = Some(window.window_handle().window_id());
        }
    }
}

impl ReportText {
    /// Request a new pass even when the previous presentation would otherwise be reusable.
    pub(in crate::chartdx) fn request(&mut self) -> bool {
        self.requested = self.window.is_some_and(covers::request_chart);
        self.requested
    }

    /// Keep idle frames out of the report-only measuring and clipping paths.
    pub(in crate::chartdx) fn recording(&self) -> bool {
        #[cfg(test)]
        if self.probe.is_some() {
            return true;
        }
        self.requested && covers::active()
    }

    /// Clip to the actual GPU mask while the fitted run's geometry is available.
    pub(in crate::chartdx) fn record(
        &mut self,
        ctx: &GpuCanvasTextContext<'_>,
        _text: &str,
        [x, y, w, h]: [f32; 4],
        cover: Option<Kind>,
    ) {
        #[cfg(not(test))]
        if cover.is_none() {
            return;
        }
        let px = |value| super::content_px(ctx, value);
        let rect = Bounds::new(point(px(x), px(y)), size(px(w), px(h))).intersect(
            &ctx.content_mask()
                .bounds
                .map(|value| gpui::px(value.0 / ctx.scale_factor())),
        );
        if rect.size.width <= gpui::px(0.) || rect.size.height <= gpui::px(0.) {
            return;
        }
        #[cfg(test)]
        if let Some(probe) = &mut self.probe {
            probe.push(tests::Run {
                text: _text.to_owned(),
                rect,
                cover,
            });
        }
        if let Some(kind) = cover {
            self.runs.push((rect, kind));
        }
    }

    /// Apply the identical anchor used by GpuCanvasTextRun::draw_aligned.
    pub(in crate::chartdx) fn label(
        &mut self,
        ctx: &GpuCanvasTextContext<'_>,
        text: &str,
        label: &PlacedLabel,
        cover: Option<Kind>,
    ) {
        self.record(
            ctx,
            text,
            [
                label.x - label.ax * label.w,
                label.y - label.ay * label.h,
                label.w,
                label.h,
            ],
            cover,
        );
    }

    /// Only a complete pass can satisfy this frame's request.
    pub(in crate::chartdx) fn finish(&mut self, ctx: &GpuCanvasTextContext<'_>) {
        if self.requested
            && let Some(window) = self.window
        {
            covers::chart_frame(window, ctx.scale_factor(), self.runs.drain(..));
            self.requested = false;
        }
    }

    /// A failed prepare can display stale text even if the driver returned an error.
    pub(in crate::chartdx) fn invalidate(&mut self) {
        if self.requested
            && let Some(window) = self.window
        {
            covers::refuse(window, covers::Refusal::MissingFrame);
        }
        self.requested = false;
        self.runs.clear();
    }
}

/// Reserve the same glyph advance in the fit, placement and draw passes, before clipping.
/// The live client also paints this run. Geist Mono gives each middle dot one digit of advance.
pub(super) const SLOT: &str = "········";

/// Keep a public order tag at its original anchor. A bare tag needs no amount slot.
pub(super) fn order_text(text: &str, priority: u8, aged: bool) -> std::borrow::Cow<'_, str> {
    if order(priority, aged).is_none() {
        return text.into();
    }
    if priority == PRIO_BUY
        && let Some(at) = text.find('[')
    {
        return if text[..at].trim().is_empty() {
            text.into()
        } else {
            format!("{SLOT} {}", &text[at..]).into()
        };
    }
    SLOT.into()
}

/// A buy caption can contain a size until filled. A position age is safe to show.
pub(super) fn order(priority: u8, aged: bool) -> Option<Kind> {
    (priority == PRIO_SELL_SIZE || (priority == PRIO_BUY && !aged)).then_some(Kind::Sum)
}

/// Depth and percentages share the cursor layout with the user's prospective size.
pub(super) fn cursor(label: CursorLabel) -> Option<Kind> {
    match label {
        CursorLabel::OrderSize => Some(Kind::Sum),
        CursorLabel::Depth | CursorLabel::Percent => None,
    }
}

/// Expanded filter columns, module names and prose can also contain user-supplied names.
pub(super) fn caption(
    field: Option<Field>,
    core: Option<u64>,
    private_venue: bool,
) -> Option<Kind> {
    match field {
        None => Some(Kind::Whole),
        Some(Field::Venue) => private_venue.then_some(Kind::Whole),
        Some(Field::Core) => Some(core.map_or(Kind::Whole, |id| Kind::Name(Alias::Core(id)))),
        Some(
            Field::OpenPnlMoney
            | Field::Exposure
            | Field::PosSize
            | Field::ExchPosSize
            | Field::LiqPrice
            | Field::SessionPnl
            | Field::SessionProfit
            | Field::CoinBalance,
        ) => Some(Kind::Sum),
        Some(
            Field::OrderStrategy
            | Field::DetectStrategy
            | Field::TradeStrategy
            | Field::DetectMsg
            | Field::TradeDetect
            | Field::TradeSellReason
            | Field::StrategyFilters,
        ) => Some(Kind::Whole),
        Some(
            Field::None
            | Field::Coin
            | Field::Quote
            | Field::ScaleBadge
            | Field::TimeScaleBadge
            | Field::CompareDelta
            | Field::LastPrice
            | Field::Delta1h
            | Field::Delta24h
            | Field::OpenPnlPct
            | Field::OpenOrders
            | Field::PositionAge
            | Field::ExchangeDelta1h
            | Field::ExchangeDelta24h
            | Field::BtcDelta1h
            | Field::BtcDelta24h
            | Field::BtcDelta72h
            | Field::Funding
            | Field::FundingIn
            | Field::CoinTags
            | Field::Bid
            | Field::Ask
            | Field::Spread
            | Field::MarkPrice
            | Field::MarkDelta
            | Field::PriceStep
            | Field::Volume24h
            | Field::WindowDelta
            | Field::WindowVolume
            | Field::WindowBuyShare
            | Field::WindowBuyVolume
            | Field::WindowSellVolume
            | Field::WindowTrades
            | Field::WindowLiquidations
            | Field::WindowSpanName
            | Field::MaxLeverage
            | Field::MaxOrder
            | Field::Leverage
            | Field::MarginMode
            | Field::ArbColumn
            | Field::TfCloseIn
            | Field::ActCancelBuy
            | Field::ActPanicSell
            | Field::ActTempBan
            | Field::ActFavorite
            | Field::ActAutoFigures
            | Field::TempBanLeft,
        ) => None,
    }
}

#[cfg(test)]
mod tests;
