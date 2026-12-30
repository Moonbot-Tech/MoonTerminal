//! Native `gpu_canvas` chart renderer replacing wgpu offscreen rendering and readback. Own-pass
//! layers follow data semantics: Combo for market history, OrderBook for a snapshot, UserData for
//! mutable user state, chrome for Grid and Background, plus native cursor and readout. GPUI renders
//! static axis text.
//!
//! Chart domain behavior lives HERE in the terminal; the GPUI fork exposes only the generic
//! `RawGpuAccess` hook. Each layer has its own file. This module contains the `ChartEngine`
//! orchestrator: per-pane data preparation WITHOUT rendering plus the `gpu_canvas` element that
//! draws inside the GPUI frame.

pub mod axes;
mod backend;
#[cfg(windows)]
pub mod background;
#[cfg(windows)]
mod base;
mod candle_window;
#[cfg(windows)]
pub mod candles;
#[cfg(windows)]
pub mod combo;
#[cfg(windows)]
pub mod cursor;
mod data_state;
mod engine;
mod figure_snap;
mod filter_headers;
mod handle;
mod helpers;
mod hits;
pub mod input;
#[cfg(any(test, target_os = "linux", target_os = "macos"))]
mod native_clip;
mod pane_layout;
mod pane_render;
mod userdata_diff;
use filter_headers::{ColumnBand, FilterHeaderHit, FilterLineHit};
mod archived_lines;
pub(crate) mod auto_figures_sync;
mod figures_sync;
mod news_sync;
pub(crate) mod trade_history_sync;
mod warn_sync;
use data_state::ChartDataState;
pub(crate) use data_state::TradeLabels;
pub use engine::ChartGhostCursor;
pub(crate) use figures_sync::FigureVisual;
pub use handle::{ChartDataHandle, OrderRenderProbe};
use helpers::{
    BOOK_FOCUS_HALF_FRAC, chart_market_diag, chart_market_diag_due, chart_market_diag_enabled,
    mix_sig, scale_badge_pct, str_sig, time_scale_ms, union_range,
};
use hits::{ActionPlacement, CursorState};
pub(super) use hits::{
    ArbHit, GRID_N_HORIZ, GRID_N_VERT, ORDER_LABEL_NEUTRAL, OrderBookLabel, OrderLabel, PRIO_BUY,
    PRIO_SELL_PCT, PRIO_SELL_SIZE, PRIO_STOP_PCT, PlacedLabel, VolumeHit,
};
pub use hits::{ChartActionButton, MarketActionState, WantedActions};
pub(crate) use pane_layout::{BookLayout, PaneAreas, pane_layout};
use pane_render::PaneRender;
use render_state::{RenderState, UdScratch};
#[cfg(windows)]
mod clip_probe;
#[cfg(windows)]
pub mod gpu;
#[cfg(windows)]
pub mod grid;
#[cfg(windows)]
pub mod hvol;
#[cfg(target_os = "macos")]
mod metal_backend;
#[cfg(windows)]
pub mod orderbook;
pub mod pane;
#[cfg(windows)]
pub mod readout;
#[cfg(windows)]
mod recovery_probe;
mod render_state;
#[cfg(windows)]
pub(crate) use recovery_probe::RecoveryImage;
mod cut_band;
pub use cut_band::CutBand;
/// The ruler's wording and tints, for the mini charts' own one.
pub(crate) mod ruler;
pub use ruler::RulerSpan;
#[cfg(windows)]
pub mod side_volume;
pub(crate) use render_state::{ARRIVAL_BORDER_PX, arrival_alpha, arrival_flash_enabled};
mod text;
pub(crate) use text::ladder_highlight;
/// The caption editor formats its sample line with the chart's OWN formatter, never a second
/// spelling of it.
pub(crate) use text::{FilterLineTarget, READOUT_PAD_X, READOUT_PAD_Y, notch_steps, preview_row};
#[cfg(any(windows, target_os = "macos"))]
mod price_ring;
#[cfg(test)]
mod tests;
pub mod types;
#[cfg(windows)]
pub mod userdata;
pub mod view;
#[cfg(target_os = "linux")]
mod wgpu_backend;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui::{
    Bounds, GpuBackend, GpuCanvasDriver, GpuCanvasHandle, GpuCanvasRetainedTextLayer,
    GpuCanvasTextContext, GpuCanvasTextRun, GpuCanvasTextTransform, GpuFrameDecision, GpuFrameInfo,
    Pixels, RawGpuAccess,
};
use moon_chart::axes::AxisSnapshot;
use moon_chart::view::Rect;
use moon_core::config::{ChartTheme, OrdersStyle};
use moon_core::data::PriceLinePoint;
use moon_core::market::{ChartHistoryBuffers, ChartHistoryCursor, MarketDataSource, MarketLabel};
use moon_core::session::order_lines::LineKind;
use moon_core::session::{CoreId, SessionManager};
use moon_core::symbol::Exchange;
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11RasterizerState, ID3D11RenderTargetView,
};

use backend::PlatformLayers;
use pane::Container;
use types::{
    BackgroundParams, BookStyle, CandleGpu, CandleStyleGpu, ChartCross, ChartViewGpu, CursorParams,
    GridParams, HvolRowGpu, HvolStyleGpu, PriceStyleGpu, ReadoutRect, SideVolumeGpu, TickStyleGpu,
    VolumeStyleGpu, cover_uv, extend_candle_upload, extend_price_upload, fill_candle_upload,
    fill_cross_upload, fill_hvol_upload, fill_liq_upload, fill_price_upload,
    fill_side_volume_upload, rgb4, rgba3,
};

const CHART_PHOTO_BACKGROUND_ENABLED: bool = false;

/// The wall clock a chart places itself by: its time origin, camera, live edge and "now" lines.
///
/// One name for all of them, because every one of them moves the pixels: a scene run holds this
/// still so that a chart comes out the same whenever in the run it is photographed. Code asking how
/// much time has passed (a double click, a recheck period) reads
/// `moon_chart::paint::now_unix_ms` instead: on a held clock that time would never pass. What moves
/// a single chart when time has passed (its own idle return to Live, a pane's TTL) stays on this
/// one: in a scene run it does not fire, which is what a picture needs.
#[cfg(not(uidoc))]
pub(crate) fn now_unix_ms() -> f64 {
    moon_chart::paint::now_unix_ms()
}

/// The wall clock a chart places itself by, held still while a scene run is on.
///
/// See the ordinary build's twin above for what belongs on this clock and what does not.
#[cfg(uidoc)]
pub(crate) fn now_unix_ms() -> f64 {
    crate::uidoc::steady_chart_ms(moon_chart::paint::now_unix_ms())
}

#[derive(Clone)]
struct ChartCanvasDriver {
    state: Rc<RefCell<RenderState>>,
    data: Weak<RefCell<ChartDataState>>,
}

impl GpuCanvasDriver for ChartCanvasDriver {
    /// Keep the chart's normal frame work, forcing fresh text for an armed window even at rest.
    fn frame(&mut self, info: GpuFrameInfo) -> GpuFrameDecision {
        let decision = if let Some(data) = self.data.upgrade() {
            data.borrow_mut().frame(info)
        } else {
            self.state.borrow_mut().frame(info)
        };
        if crate::problem_report::covers::active() && self.state.borrow_mut().report_text.request()
        {
            GpuFrameDecision::RequestPresent
        } else {
            decision
        }
    }

    /// Skip a failed GPU preparation without ending the run.
    fn prepare_gpu(&mut self, ctx: &mut gpui::GpuCanvasPrepareContext<'_>) -> anyhow::Result<()> {
        let result =
            moon_core::problem_report::runs::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.state.borrow_mut().prepare_gpu(&ctx.gpu)
            }));
        match result {
            Ok(result) => result,
            Err(e) => {
                let msg = e
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| e.downcast_ref::<String>().map(|s| s.as_str()))
                    .unwrap_or("<non-string panic>");
                log::error!("chart gpu_canvas prepare PANIC (кадр пропущен): {msg}");
                moon_core::detect_diag::line(&format!("[gpu_canvas] prepare PANIC: {msg}"));
                Ok(())
            }
        }
    }

    /// Publish measured axis geometry only after the RenderState borrow and text pass complete.
    fn prepare_text(&mut self, ctx: &mut GpuCanvasTextContext<'_>) -> anyhow::Result<()> {
        let result =
            moon_core::problem_report::runs::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.state.borrow_mut().prepare_text(ctx)
            }));
        match result {
            Ok(result) => {
                // On an error GPUI can fall back to text retained before the capture.
                if result.is_err() {
                    self.state.borrow_mut().report_text.invalidate();
                }
                if let Some(width) = result?
                    && let Some(data) = self.data.upgrade()
                {
                    data.borrow_mut().set_price_axis_width(width);
                }
                Ok(())
            }
            Err(e) => {
                let msg = e
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| e.downcast_ref::<String>().map(|s| s.as_str()))
                    .unwrap_or("<non-string panic>");
                // GPUI can present the partial pass because this handler returns success.
                if let Ok(mut state) = self.state.try_borrow_mut() {
                    state.report_text.invalidate();
                } else {
                    crate::problem_report::covers::invalidate_chart();
                }
                log::error!("chart gpu_canvas text PANIC (text skipped): {msg}");
                moon_core::detect_diag::line(&format!("[gpu_canvas] text PANIC: {msg}"));
                Ok(())
            }
        }
    }

    /// Contain a failed draw within its frame.
    fn draw(&mut self, ctx: &mut gpui::GpuCanvasDrawContext<'_>) -> anyhow::Result<()> {
        let result =
            moon_core::problem_report::runs::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.state.borrow_mut().draw_gpu(&ctx.gpu)
            }));
        match result {
            Ok(result) => result,
            Err(e) => {
                let msg = e
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| e.downcast_ref::<String>().map(|s| s.as_str()))
                    .unwrap_or("<non-string panic>");
                log::error!("chart gpu_canvas PANIC (кадр пропущен): {msg}");
                moon_core::detect_diag::line(&format!("[gpu_canvas] PANIC: {msg}"));
                Ok(())
            }
        }
    }
}

#[derive(Clone)]
pub struct ChartEngine {
    container: Rc<RefCell<Container>>,
    state: Rc<RefCell<RenderState>>,
    data: Rc<RefCell<ChartDataState>>,
    canvas: GpuCanvasHandle,
    epoch: f64,
    theme: ChartTheme,
    orders: OrdersStyle,
    scale: Option<f32>,
    follow: bool,
    /// Whether the per-chart Live scope is in force (#688): the toolbar flag freezes this engine's
    /// clock instead of parking its panes, and a pan never leaves this engine.
    live_per_chart: bool,
    /// The backend Live-resume generation this engine last applied; `None` until the first
    /// frame. A newer one under the per-chart scope re-anchors every pane, even one this engine
    /// never saw paused because it was not drawn (#688).
    seen_resume_gen: Option<u64>,
    present_rate_hz: f32,
}
