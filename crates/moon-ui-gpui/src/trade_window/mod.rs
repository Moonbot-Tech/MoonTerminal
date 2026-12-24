//! A dedicated window focusing one closed trade with optional Report-period neighbours.
//!
//! # What it answers
//!
//! Clicking a closed trade in the Report used to move the MAIN chart's viewport onto the trade's
//! interval and fetch nothing, so the entry and exit arrows regularly landed over empty space and
//! the user's own chart was dragged away from whatever they were watching. This window answers the
//! question that gesture was really asking — "show me this trade" — without touching the main
//! chart at all: it fetches the market around the trade from the exchange's public REST and draws
//! it here, beside the trade's own figures.
//!
//! # How the frozen data reaches the chart
//!
//! The window owns its own [`ChartPanel`], and therefore its own chart engine. That engine is
//! handed a `moon_core::market::trade_replay::TradeReplaySeries` for its frozen candles and prints.
//! Price lines supplement those rows from retained history, bounded to the replay's own window.
//! Because the override lives on the engine rather than in any registry, a
//! replay is structurally incapable of reaching the user's main chart: that engine holds `None`
//! and there is no shared key the two could collide on.
//!
//! # Why a whole `ChartPanel` and not a bare engine
//!
//! The engine draws pixels; everything AROUND them — theme and settings application, scene
//! visibility, sizing, wheel and hover input, and crucially the userdata pass that turns closed
//! trades into the entry/exit arrows — lives in `ChartPanel`. Hosting a bare engine here would
//! mean either a window with no arrows and no crosshair, or a second copy of that machinery, which
//! is exactly the parallel mechanism this project forbids.
//!
//! # Window ownership and dismissal
//!
//! The root owns the focus handle because both the things this window listens for are WINDOW
//! commands — Escape closes it, and the configured window-local hotkeys (price scale, super-zoom)
//! act on its own chart — so both must reach the view whatever descendant holds focus. The header
//! mounts the frame's close control as the visible dismissal affordance; the key is the fallback
//! for a taskbar-hidden window whose chrome cannot be reached.
//!
//! # Two hosts
//!
//! The same view also lives as a PANE under the tuner's deal table ([`Host::Embedded`]): the
//! trade the table selects, drawn exactly as its window would draw it, plus the trades a variant
//! of the strategy would have made ([`TradeWindowView::set_model_trades`]). A pane owns no
//! window: no geometry to remember, no taskbar entry, no focus of its own and no keys — its host
//! window has its own — and the figures rail keeps a switch of its own, hidden by default.
//!
//! A pane may be on a ticker over a whole period instead of a trade ([`ticker`]).

mod figures;
pub(crate) mod frame;
mod hotkeys;
pub(crate) mod open_record;
mod render;
mod saved_chart;
mod settings;
mod stored_prices;
mod strategy;
#[cfg(test)]
mod tests;
pub(crate) mod ticker;
mod traces;
mod window;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use crate::Backend;
use crate::panels::chart::ChartPanel;
use gpui::*;
use moon_core::db::{ChartTradeRecord, TradeMeta};
use moon_core::market::trade_replay::worker::{self, TradeReplayRequest};
use moon_core::market::trade_replay::{
    TickStatus, TickThinning, TradeReplayEmpty, TradeReplayFailure, TradeReplayOutcome,
    TradeReplaySeries, TradeReplaySource, replay_window_ms,
};
use moon_core::session::CoreId;
use moon_core::venue::Brand;

pub(crate) use window::{TradeSeed, embedded_trade_view, open_trade_window};

/// Publish a completed selection only while it belongs to the latest re-click.
/// The callback includes trace requests, so stale results cannot cause side effects either.
///
/// Args:
///     current: Generation of the latest replacement request.
///     completed: Generation that produced this selection.
///     publish: Publication to run only for the current generation.
fn apply_current_selection(current: u64, completed: u64, publish: impl FnOnce()) {
    if completed == current {
        publish();
    }
}

/// Where a trade view lives.
pub(crate) enum Host {
    /// A window of its own, opened from a Report or a deal row.
    Window {
        /// Native window id, used to unregister exactly this window and no other.
        window_id: WindowId,
        /// Live taskbar-suppression burst; replaced on every activation and cancelled on release.
        taskbar_hide: crate::window::windowing::TaskbarHideTask,
        /// Offset this window was opened at, so [`remembered_geometry`] knows not to persist it
        /// back.
        cascade_px: f32,
        /// Keeps the window's clear colour on the active theme.
        ground: crate::design::FacetGround,
    },
    /// A pane inside another view — the tuner's deal table. See the module doc.
    Embedded,
}

impl Host {
    /// Whether the view is a pane rather than a window.
    pub(crate) fn embedded(&self) -> bool {
        matches!(self, Self::Embedded)
    }
}

/// What the window is currently able to show.
///
/// Every arm renders inside the SAME layout: the header and the figures rail never move, so a
/// state change reads as the chart area answering rather than as the window rebuilding itself.
#[derive(Clone, Debug)]
pub(crate) enum TradeWindowState {
    /// The fetch is in flight. The figures rail is already complete.
    Loading,
    /// Rows are on screen; the caption states which kind they are.
    ///
    /// `tf_min` is the timeframe of the rows ACTUALLY DRAWN, in minutes, carried here so the
    /// caption can state it instead of asserting one. It used to be a constant string reading
    /// "minute candles" while the panel resampled the minute rows into the user's global
    /// five-minute bucket — a wrong label over real-money data, which is worse than an honest gap.
    /// A typed number rather than a formatted string, because this value is produced beside
    /// `moon-core` data and only the UI can localize the sentence around it.
    ///
    /// The next four fields exist for the same reason: the caption cannot ask the network again
    /// for a fact only the fetch answer holds, so each is read off the series once, in `apply`,
    /// before it is moved into the panel.
    Ready {
        source: TradeReplaySource,
        tf_min: u16,
        /// How the tick attempt for this window ended — what a `Klines1m` caption NAMES as its
        /// reason. `Served` only ever rides a `Ticks` source.
        tick_status: TickStatus,
        /// How the `Ticks` points were fitted into the tick budget. Always `Raw` on `Klines1m`.
        thinning: TickThinning,
        /// Whether the `Ticks` points cover only part of the window. Always `false` on
        /// `Klines1m`.
        partial: bool,
        /// Whether the `Ticks` points are two stretches BY DESIGN — a long position, whose window
        /// asked for ticks only around the entry and around the exit — and both stretches are
        /// there. Both halves are needed: the shared tile store can hand a short position two
        /// islands too (a gap, not a design), and a core archive can bracket a long position
        /// whole (one stretch, middle included). Always `false` on `Klines1m`, whose coverage is
        /// empty.
        ends: bool,
        /// Brand of the venue the rows came from, so a `NoRoute` caption can name it; `None` for
        /// a venue the exchange directory does not know, whose rows are its core's own prints.
        /// Read off `series.venue` rather than kept as a `TradeWindowView` field: `window.rs`'s
        /// construction of that struct is outside this branch's file bounds, so nothing here may
        /// add a field it would have to initialize.
        brand: Option<Brand>,
    },
    /// Nothing to draw, for a reason the window names.
    Empty(TradeReplayEmpty),
    /// The fetch did not produce an answer.
    Failed(TradeReplayFailure),
}

impl TradeWindowState {
    /// Whether a Retry button can achieve anything from this state.
    ///
    /// A missing endpoint and a degenerate window are permanent facts about this trade, and
    /// offering a retry for them would be a button that is guaranteed to do nothing.
    ///
    /// Returns:
    ///     `true` when retrying may change the answer.
    fn retryable(&self) -> bool {
        match self {
            Self::Loading | Self::Ready { .. } => false,
            Self::Empty(empty) => matches!(
                empty,
                TradeReplayEmpty::NoDataInWindow | TradeReplayEmpty::CoreNotConnected
            ),
            Self::Failed(_) => true,
        }
    }
}

/// Fold one observed window rectangle into the geometry every trade window is restored from.
///
/// A free function, and a pure one, so the RULE can be exercised without a window — the same reason
/// [`render::rail_wraps`] is one. A test that only compared constants would stay green through an
/// inverted branch, and this branch is the difference between a remembered position and one that
/// walks off the screen.
///
/// # The cascade must not round-trip
///
/// Two trade windows may be open at once, and the second is opened at a small offset so it does not
/// land exactly on the first. That offset is a placement for THIS open, not something the user
/// chose. Persisting it would add another offset on the next open, and another after that: the
/// remembered position walks by one step per open, forever, and is discovered only once the window
/// has crawled off the display.
///
/// So a window that was cascaded persists its SIZE ONLY, keeping the origin already remembered.
/// Size never walks — the cascade moves the origin and nothing else — so there is no reason to
/// withhold it. The honest cost, stated rather than hidden: if the user closes the first window and
/// then drags the second, that drag does not redefine the remembered origin. That is bounded to one
/// offset; the alternative is unbounded drift.
///
/// With nothing remembered yet there is no origin to KEEP, so the cascade is SUBTRACTED back out
/// instead. Taking the observed rectangle whole there would seed the shared memory one step away
/// from where the window would have opened, and every later window would inherit that. Undoing a
/// known offset is exact, not a guess: it is the same number this window was opened with.
///
/// Args:
///     previous: Geometry remembered so far, if any.
///     observed: The rectangle this window currently occupies.
///     cascade_px: Offset this window was opened with; `0.0` for an uncascaded window.
///
/// Returns:
///     The geometry to remember.
pub(super) fn remembered_geometry(
    previous: Option<moon_core::config::layout::GeomRect>,
    observed: moon_core::config::layout::GeomRect,
    cascade_px: f32,
) -> moon_core::config::layout::GeomRect {
    let mut next = observed.keeping_display_of(previous);
    if cascade_px != 0.0 {
        match previous {
            // The display travels with the origin: keeping one and not the other would remember a
            // point on a monitor it was never measured against.
            Some(previous) => {
                next.x = previous.x;
                next.y = previous.y;
                next.display_uuid = previous.display_uuid;
            }
            // Saturating, because the offset is applied to a signed coordinate that a window
            // dragged to the far edge of a large desktop can already have near the type's bound.
            None => {
                let step = cascade_px as i32;
                next.x = next.x.saturating_sub(step);
                next.y = next.y.saturating_sub(step);
            }
        }
    }
    next
}

/// Lift a record's core-local entry/exit stamps onto the true-UTC axis, in milliseconds.
///
/// A free function, and a pure one, so the rule can be exercised without a window. This window is
/// worse off than a display bug on a skewed core: the pair is compared against a REAL exchange's
/// true-UTC candle stamps, so the uncorrected pair fetches the wrong range entirely. Mixed
/// precision inside one second is reconciled here so a seconds-truncated exit cannot precede an
/// ms-exact entry and make the window unreplayable.
///
/// Args:
///     record: The trade being shown.
///     axis: This session's current report axis.
///
/// Returns:
///     `(buy_utc_ms, close_utc_ms)`, in milliseconds.
pub(super) fn utc_stamps_ms(
    record: &ChartTradeRecord,
    axis: &moon_core::db::ReportAxis,
) -> (i64, i64) {
    axis.stamp_pair_to_utc_ms(record.buy_stamp(), record.close_stamp(), record.core_uid)
}

/// Resolve one trade's metadata into the strings its chart captions print.
///
/// The STRATEGY is the half that has to happen up here: the replica stores a Delphi-signed id, and
/// the name behind it lives in the session's strategy store — the same lookup the Report row menu
/// makes, so a trade names its strategy identically in both places. A core the terminal is no
/// longer connected to has no name to give, and the id is printed instead: a number the reader can
/// still match against their own strategy list beats an empty caption.
///
/// The id is the RECORD's ([`ChartTradeRecord::strategy_id`]), not a second read of the raw
/// column: it is the Report's own attribution, so a liquidation the Report credits to its owner
/// strategy is named — and painted — as that strategy here too.
///
/// Args:
///     backend: Live state holding the session and its strategy store.
///     core: Core that recorded the trade.
///     strategy_id: The strategy the Report credits the trade to; `None` for none.
///     meta: What the replica answered for it.
///
/// Returns:
///     The caption strings, and whether the strategy could actually be NAMED — `false` means the
///     number is standing in, and the window keeps asking until the core's strategy list arrives.
pub(super) fn trade_labels(
    backend: &Backend,
    core: CoreId,
    strategy_id: Option<i64>,
    meta: &TradeMeta,
) -> (crate::chartdx::TradeLabels, bool) {
    let name = strategy_id.and_then(|id| strategy_name(backend, core, id));
    // Named when there was nothing to name, too: a trade that carries no strategy at all is not
    // waiting for one to arrive.
    let named = strategy_id.is_none() || name.is_some();
    let strategy = name
        // The signed number, because that is what the Report's own `strategyid` cell shows the
        // reader — a caption standing in for a name has to match the table the window opened from.
        .or_else(|| strategy_id.map(|id| id.to_string()))
        .unwrap_or_default();
    (
        crate::chartdx::TradeLabels {
            strategy,
            detect: meta.detect.clone(),
            sell_reason: meta.sell_reason.clone(),
        },
        named,
    )
}

/// What one worker answer does to an already-drawn (or still-loading) window.
///
/// One function rather than three predicates, so the whole state transition is pinnable by a
/// test without a GPUI harness — nothing in this repo renders GPUI in tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Fold {
    /// Whether `outcome` replaces `state` at all. A drawn window never regresses to an error or
    /// empty message; once it is [`TradeWindowState::Ready`], only a tick upgrade or a terminal
    /// answer that resolves its provisional `Pending` caption is let through.
    pub accept: bool,
    /// Whether the user's own candle mode should be restored before this outcome is drawn.
    pub restore_candle_mode: bool,
    /// Whether the trade's arrows and viewport should be (re)framed for this outcome.
    pub frame: bool,
}

/// Decide what one worker answer does to the window's state.
///
/// Args:
///     state: What the window currently shows, i.e. what the LAST accepted outcome produced.
///     published_this_sequence: Whether a picture has already been framed for the fetch
///         `outcome` belongs to — `false` for a request's first outcome, `true` for its second.
///     outcome: The answer being folded in.
///
/// Returns:
///     The decision. `accept == false` means `outcome` is dropped and `state` is left exactly as
///     it is.
pub(super) fn fold_outcome(
    state: &TradeWindowState,
    published_this_sequence: bool,
    outcome: &TradeReplayOutcome,
) -> Fold {
    let accept = match state {
        // Venue publication is deferred, but the core may still deliver its archive.
        TradeWindowState::Ready {
            tick_status: TickStatus::ArchivePending { .. },
            ..
        } => matches!(outcome, TradeReplayOutcome::Ready(series)
            if series.source == TradeReplaySource::CoreTicks && !series.is_empty()),
        // Pending candles may become streaming ticks; further groups replace those ticks until
        // a final answer settles the caption. Never regress a visible tape to candles or an error.
        TradeWindowState::Ready { tick_status, .. } => {
            matches!(
                tick_status,
                TickStatus::Pending | TickStatus::Streaming | TickStatus::AwaitingCore
            ) && matches!(
                outcome,
                TradeReplayOutcome::Ready(series)
                    if series.tick_status != TickStatus::Pending && !series.is_empty()
                        && (*tick_status != TickStatus::Streaming || series.source.is_ticks())
            )
        }
        // Loading, Empty or Failed has nothing on screen to protect.
        TradeWindowState::Loading | TradeWindowState::Empty(_) | TradeWindowState::Failed(_) => {
            true
        }
    };
    Fold {
        accept,
        // Keyed on the outcome's SOURCE, never on its position in the sequence: protocol item 2's
        // reopen case delivers a settled `Ticks` series as the FIRST outcome, and a position-keyed
        // rule would leave a reopened window stuck in the candle stage's forced mode.
        restore_candle_mode: accept
            && matches!(outcome, TradeReplayOutcome::Ready(series) if series.source.is_ticks()),
        // The upgrade re-uses the picture already framed rather than re-framing it, so a user who
        // panned while the ticks loaded is not yanked back to the trade.
        frame: accept && !published_this_sequence,
    }
}

/// Name one strategy through the session's own store.
///
/// `as u64` because the store keys strategies by the same bits the wire carries, which is the
/// conversion every other id-bearing lookup in the terminal makes.
///
/// Args:
///     backend: Live state holding the session.
///     core: Core that owns the strategy.
///     id: Delphi-signed identity from the replica.
///
/// Returns:
///     The user's own name for it, or `None` while that core's list has not arrived.
fn strategy_name(backend: &Backend, core: CoreId, id: i64) -> Option<String> {
    crate::strategies::logic::row(backend.session.store(), core, id as u64).map(|s| s.name.clone())
}

/// One trade-detail window.
pub(crate) struct TradeWindowView {
    backend: Entity<Backend>,
    /// The chart this window draws, carrying the frozen replay.
    panel: Entity<ChartPanel>,
    /// The trade being shown; every figure comes from here and needs no network.
    record: ChartTradeRecord,
    /// The ticker shown instead of a trade ([`ticker`]); [`Self::record`] then only names it.
    ticker: Option<ticker::Ticker>,
    /// Full Report-period snapshot retained independently of the drawing preference.
    history: std::rc::Rc<Vec<ChartTradeRecord>>,
    /// Projection prepared alongside the full snapshot.
    prepared_history: std::rc::Rc<crate::chartdx::trade_history_sync::PreparedTradeHistory>,
    /// Stable nearest rows prepared with the snapshot off-thread; shared by trace asks and draws.
    neighbours: Vec<ChartTradeRecord>,
    /// Replacing this task cancels the previous re-click's neighbour selection.
    history_selection: Option<Task<()>>,
    /// Latest re-click, independent of replay fetches and checked again before publication.
    history_generation: u64,
    /// This window's drawing preference, remembered for later opens.
    show_other_trades: bool,
    /// Frame the window on the trade itself rather than on the fixed context; see [`frame`].
    fit_trade: bool,
    /// Whether the reader asked for the fitted frame IN THIS WINDOW (ticked the fit switch or the
    /// neighbours while it is on). Until then the window stays on the trade's own fills — the
    /// frame it opened on and "Show trade" returns to — even with the switch remembered on, so an
    /// entry placed an hour earlier never shrinks a seconds-long deal to a sliver on open.
    fit_engaged: bool,
    /// Hide the figures rail, leaving the chart the whole window.
    hide_rail: bool,
    /// Print the trade's own captions — strategy, detect, sell reason — at the top of the chart.
    show_labels: bool,
    /// Shade the entry corridor the core saved, from the order's placement to its fill.
    show_corridor: bool,
    /// Trades a model says a variant of the strategy would have made — the tuner's pane hands
    /// them over; a window of its own draws none.
    model_trades: Vec<moon_chart::frozen_overlay::OverlayTrade>,
    /// The corridors those variants' orders walked, placement by placement — shaded under the
    /// same switch as the fact's corridor ([`Self::show_corridor`]).
    model_corridor: Vec<moon_chart::frozen_overlay::OverlayBand>,
    /// Let the fetch run its tick stage; off, the window draws the bars alone.
    load_ticks: bool,
    /// The fitted frame the last store rebuild produced — the subject's span widened by the
    /// neighbours within reach — so a toggle can re-frame without a rebuild, and a rebuild that
    /// moved nothing does not yank a reader who panned.
    fit_frame: Option<(i64, i64)>,
    /// The frame last handed to the chart, so the same interval is never applied twice.
    applied_frame: Option<(i64, i64)>,
    /// Whether the header's ⚙ popup is up; see [`settings`].
    settings_open: bool,
    /// The trade-window candle setting this window last pinned its candles from.
    ///
    /// Captions reach the panel by its holding no override at all: it re-reads the kind's stored
    /// set on every backend notification. The candles cannot travel that way — the panel's candle
    /// override is always in place, because it carries the window's timeframe pin — so
    /// `settings::follow_candle_default` re-pins from the stored set whenever this differs from
    /// it, whichever window's popup moved it.
    candles_followed: moon_core::market::CandleViewCfg,
    /// The graphics this window last pinned on its panel: the trade-window kind's stored set with
    /// the main chart's trade-cross size (`settings::drawn_graphics`). An override for the same
    /// reason as the candles — that one field comes from another chart, which the panel's own
    /// kind default cannot name — re-pinned by `settings::follow_graphics` whenever it differs.
    graphics_followed: moon_core::config::ChartGraphicsCfg,
    /// Core and exchange-native market the trade was resolved to.
    core: CoreId,
    market: String,
    /// Entry and exit stamps, already formatted in the Report's own clock.
    ///
    /// Passed in by the opener, on the axis of the table the user clicked, and formatted again on
    /// the shared report axis when the display zone moves ([`Self::follow_display_time`]).
    stamps: (String, String),
    state: TradeWindowState,
    /// Whether the current sequence's picture has already been framed (arrows + viewport), so a
    /// tick upgrade landing on top of it does not yank back a user who panned while it loaded.
    /// Reset to `false` every [`Self::fetch`], set once `fold_outcome`'s `frame` fires.
    framed_this_sequence: bool,
    /// The mode the user's own chart is actually on, captured in `window.rs` before the candle
    /// stage's `CANDLE_MODE_OFF` force is applied. A tick outcome restores it — see
    /// [`Self::restore_candle_mode`] — because a tick series has no reason to hide behind that
    /// force: it draws points, not candles.
    user_candle_mode: u8,
    /// Monotonic dispatch counter, so a Retry supersedes an in-flight fetch instead of racing it.
    sequence: u64,
    /// What the replica said this trade carried — detect line and exit reason — kept so the
    /// captions can be rebuilt when the strategy is named LATER.
    ///
    /// A core still connecting has no strategy list yet, and the window would otherwise print the
    /// raw id for its whole life — the Report's dedup path re-focuses an open window rather than
    /// rebuilding it, so there is no second chance anywhere else. The id itself is
    /// [`Self::record`]'s, the Report's own attribution.
    meta: TradeMeta,
    /// Whether the strategy still has to be named. Cleared the moment it is, so the backend
    /// observer stops walking a core's strategy list — which runs into the thousands — per notify.
    strategy_pending: bool,
    /// Strategy revision this window last searched, so an unchanged list costs one compare.
    ///
    /// `None` covers "that core is not in the store at all", which is its own state and must not
    /// read as revision zero — a core that arrives with an empty list would then never be searched.
    strategies_rev: Option<u64>,
    /// What `strategies.sqlite` says about the trade's strategy: its saved head and the version in
    /// effect at entry. `None` until the one background read at open lands — see [`strategy`].
    strategy_lookup: Option<strategy::StrategyLookup>,
    /// Where this window stands with the trade's archived order lines — see [`traces`].
    traces: traces::TraceState,
    /// Signature of the resolver stamps last built into the archived store — the subject's and
    /// each neighbour's — so a resolver wake that changed nothing of this window's costs one
    /// compare. Stamps, not `Arc` addresses: a dropped allocation can be reused by a new answer.
    traces_sig: u64,
    /// The recorder's exchange key and the span the last fetch read the price file over, so a
    /// station pull that filed more can read the same stretch again; `None` before a fetch got
    /// that far.
    stored_prices_at: Option<(String, i64, i64)>,
    /// Whether the price file held lines over the current fetch's stretch: `None` until its read
    /// answers. Decides whether the saved chart is asked for its lines, and whether those lines
    /// are drawn — the file's own lines win wherever it has them.
    stored_prices_held: Option<bool>,
    /// The Last and Mark lines the core's saved chart brought for this trade, laid wherever the
    /// price file holds nothing; kept across the re-fetch the saved prints start.
    saved_prices: Option<std::rc::Rc<moon_core::market::price_recorder::StoredPriceLines>>,
    /// Where this window stands with its trade's saved chart; see [`saved_chart::SavedChartState`].
    saved_chart: saved_chart::SavedChartState,
    /// Whether the last replay answer applied left the trade without prints, and when to ask.
    chart_gap: moon_core::market::trade_replay::saved_chart::ChartGap,
    /// How many neighbours' lines the current store draws, for the rail's block.
    neighbours_drawn: usize,
    /// Revision stamped on each rebuilt archived store, so the chart sees every rebuild as new.
    frozen_rev: u64,
    /// Set when the window closes, so the worker abandons the remaining pages.
    cancel: Arc<AtomicBool>,
    /// Identity of this window's own series, so two windows never share a chart revision.
    identity: u64,
    /// A window of its own, or a pane; see [`Host`].
    host: Host,
    /// Window-root focus handle, so a key press reaches this view rather than only the chart.
    ///
    /// The root owns the handle because both the things this window listens for are WINDOW
    /// commands — Escape closes it, and the configured window-local hotkeys (price scale,
    /// super-zoom) act on its own chart — so both must reach the view whatever descendant holds
    /// focus.
    focus: FocusHandle,
    /// Reads Caps Lock and lone-modifier presses out of this window's modifier-change stream.
    ///
    /// Per window because one such press spans several events, so the state cannot be local to
    /// the handler. Same role as the detached chart host's own watch.
    modifier_watch: moon_ui::MoonHotkeyModifierWatch,
}

impl TradeWindowView {
    /// Adopt a newly clicked Report snapshot without resetting the existing window's view.
    /// A replica correction can change the newly read focus stamp; this window deliberately keeps
    /// its original record and replay, so prepare neighbours around THAT record off-thread too.
    /// Replacing the retained task cancels superseded work; its generation also gates publication.
    ///
    /// Args:
    ///     history: Full snapshot from the newly clicked Report period.
    ///     prepared: Camera-independent chart inputs prepared for that snapshot.
    ///     cx: View context used to schedule selection.
    fn replace_history(
        &mut self,
        history: Vec<ChartTradeRecord>,
        prepared: crate::chartdx::trade_history_sync::PreparedTradeHistory,
        cx: &mut Context<Self>,
    ) {
        self.history_generation = self.history_generation.wrapping_add(1);
        let generation = self.history_generation;
        let focus = self.record.clone();
        self.history_selection = Some(cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            let (history, prepared, neighbours) = executor
                .spawn(async move {
                    let neighbours = traces::select_neighbours(&history, &focus);
                    (history, prepared, neighbours)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.apply_history(generation, history, prepared, neighbours, cx);
            });
        }));
    }

    /// Publish the latest snapshot and its prepared trace neighbours together on the UI thread.
    /// A superseded generation changes neither retained rows nor chart/trace state.
    ///
    /// Args:
    ///     generation: Replacement request that produced these rows.
    ///     history: Full Report-period snapshot.
    ///     prepared: Chart inputs built for that snapshot off-thread.
    ///     neighbours: Stable nearest rows prepared for the retained focus.
    ///     cx: View context used to publish chart and trace updates.
    fn apply_history(
        &mut self,
        generation: u64,
        history: Vec<ChartTradeRecord>,
        prepared: crate::chartdx::trade_history_sync::PreparedTradeHistory,
        neighbours: Vec<ChartTradeRecord>,
        cx: &mut Context<Self>,
    ) {
        apply_current_selection(self.history_generation, generation, || {
            self.history = std::rc::Rc::new(history);
            self.prepared_history = std::rc::Rc::new(prepared);
            self.neighbours = neighbours;
            let history = self.chart_history(cx);
            self.panel.update(cx, |panel, pcx| {
                panel.publish_trade_history(history, self.prepared_history.exits.clone(), pcx);
            });
            // New neighbours may have arrived with the snapshot; resolve the ones not yet known and
            // redraw with whatever is already in hand.
            self.request_neighbour_traces(cx);
            self.sync_traces(true, cx);
            cx.notify();
        });
    }

    /// Stage the full projection and select the retained rows or the one focused marker.
    fn chart_history(&self, cx: &App) -> std::rc::Rc<Vec<ChartTradeRecord>> {
        if self.ticker.is_some() {
            return Default::default();
        }
        let history = visible_history(&self.history, &self.record, self.show_other_trades);
        if self.show_other_trades {
            self.panel
                .read(cx)
                .debug_data_handle()
                .prepare_frozen_trade_history(&history, &self.prepared_history);
        }
        history
    }

    /// Change only the published arrow set and remember the preference through layout persistence.
    /// The retained snapshot makes toggling independent of DB reads, replay fetches and framing.
    fn set_other_trades(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_other_trades == show {
            return;
        }
        self.show_other_trades = show;
        // A neighbour toggle under the fit switch is a request for the fitted frame.
        self.fit_engaged |= self.fit_trade;
        let history = self.chart_history(cx);
        self.panel.update(cx, |panel, pcx| {
            panel.publish_trade_history(history, self.prepared_history.exits.clone(), pcx);
        });
        self.backend.update(cx, |backend, _| {
            if backend.layout.trade_window_other_trades != Some(show) {
                backend.layout.trade_window_other_trades = Some(show);
                backend.layout_dirty = true;
            }
        });
        // The neighbours' archived lines follow their arrows: resolved on tick (what is already
        // in hand is reused), dropped from the store on untick — and a fitted frame takes the
        // shown neighbours in, so it follows the tick too.
        self.request_neighbour_traces(cx);
        self.sync_traces(true, cx);
        self.reframe(cx);
        cx.notify();
    }

    /// Switch between framing on the trade and framing on the fixed context, and remember it.
    fn set_fit_trade(&mut self, fit: bool, cx: &mut Context<Self>) {
        if self.fit_trade == fit {
            return;
        }
        self.fit_trade = fit;
        self.fit_engaged = fit;
        self.backend.update(cx, |backend, _| {
            if backend.layout.trade_window_fit != Some(fit) {
                backend.layout.trade_window_fit = Some(fit);
                backend.layout_dirty = true;
            }
        });
        // The auto-Y band the store carries follows the switch; the store itself is unchanged.
        self.sync_traces(true, cx);
        self.reframe(cx);
        cx.notify();
    }

    /// Switch the tick stage on or off, remember it, and fetch again under the new rule.
    ///
    /// A fresh fetch either way: on, the stage has to run for this window; off, a stage already
    /// streaming has to be superseded (the sequence counter drops its later pages) and the bars
    /// shown alone.
    fn set_load_ticks(&mut self, load: bool, cx: &mut Context<Self>) {
        if self.load_ticks == load {
            return;
        }
        self.load_ticks = load;
        self.backend.update(cx, |backend, _| {
            if backend.layout.trade_window_ticks != Some(load) {
                backend.layout.trade_window_ticks = Some(load);
                backend.layout_dirty = true;
            }
        });
        self.fetch(cx);
    }

    /// Show or hide the figures rail, and remember it — a pane in its own slot, since it shares
    /// its tab with a table and a grid where a window has the screen.
    fn set_hide_rail(&mut self, hide: bool, cx: &mut Context<Self>) {
        if self.hide_rail == hide {
            return;
        }
        self.hide_rail = hide;
        let embedded = self.host.embedded();
        self.backend.update(cx, |backend, _| {
            let slot = match embedded {
                true => &mut backend.layout.analytics_trade_hide_rail,
                false => &mut backend.layout.trade_window_hide_rail,
            };
            if *slot != Some(hide) {
                *slot = Some(hide);
                backend.layout_dirty = true;
            }
        });
        cx.notify();
    }

    /// Print or drop the trade's own captions, and remember it — a pane in its own slot, as its
    /// rail. Off hands the chart no trade to caption, and the three trade fields print nothing
    /// (`chartdx::text::labels`); on names the strategy afresh, as the window's first paint does.
    fn set_show_labels(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_labels == show {
            return;
        }
        self.show_labels = show;
        let embedded = self.host.embedded();
        let labels = self.backend.update(cx, |backend, _| {
            let slot = match embedded {
                true => &mut backend.layout.analytics_trade_labels,
                false => &mut backend.layout.trade_window_labels,
            };
            if *slot != Some(show) {
                *slot = Some(show);
                backend.layout_dirty = true;
            }
            show.then(|| {
                let strategy_id = self.record.strategy_id;
                std::rc::Rc::new(trade_labels(backend, self.core, strategy_id, &self.meta).0)
            })
        });
        self.panel.update(cx, |panel, pcx| {
            panel.attach_trade_labels(labels, pcx);
        });
        cx.notify();
    }

    /// Shade the entry corridor or stop, and remember it for every trade view.
    fn set_show_corridor(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_corridor == show {
            return;
        }
        self.show_corridor = show;
        self.backend.update(cx, |backend, _| {
            if backend.layout.trade_window_moonshot_zone != Some(show) {
                backend.layout.trade_window_moonshot_zone = Some(show);
                backend.layout_dirty = true;
            }
        });
        // The band rides the overlay the store rebuild hands over, and joins the fitted band.
        self.sync_traces(true, cx);
        cx.notify();
    }

    /// The trades a variant of the strategy would have made on this trade's tape, drawn beside
    /// the fact in the variants' own pens, and the corridors their orders walked. The tuner's
    /// pane calls this whenever the variants or the selected trade change; an unchanged set
    /// costs one compare.
    ///
    /// Args:
    ///     trades: The modelled trades, in Unix UTC ms.
    ///     corridor: Their corridors, shaded while the MoonShot zone switch is on.
    ///     cx: View context.
    pub(crate) fn set_model_trades(
        &mut self,
        trades: Vec<moon_chart::frozen_overlay::OverlayTrade>,
        corridor: Vec<moon_chart::frozen_overlay::OverlayBand>,
        cx: &mut Context<Self>,
    ) {
        if self.model_trades == trades && self.model_corridor == corridor {
            return;
        }
        self.model_trades = trades;
        self.model_corridor = corridor;
        self.sync_traces(true, cx);
    }

    /// Format the entry and exit again for the display zone in force, as the chart's axis does.
    fn follow_display_time(&mut self, cx: &mut Context<Self>) {
        let axis = self
            .backend
            .read(cx)
            .report_axis(&crate::chartdx::axes::display_zone());
        self.stamps = open_record::trade_stamps(&self.record, &axis);
        cx.notify();
    }

    /// The frame this window wants right now — the one it opens on and "Show trade" returns
    /// to, by [`frame::opening_frame`]: the trade, widened to its placement and neighbours while
    /// the fit switch is on.
    ///
    /// Returns:
    ///     The interval and the padding to show it with, or `None` when the stamps describe none.
    fn wanted_frame(&self, cx: &App) -> Option<((i64, i64), f32)> {
        let (buy_utc_ms, close_utc_ms) = utc_stamps_ms(
            &self.record,
            &self
                .backend
                .read(cx)
                .report_axis(&crate::chartdx::axes::display_zone()),
        );
        let fitted = if self.fit_trade && self.fit_engaged {
            self.fit_frame
        } else {
            None
        };
        frame::opening_frame(buy_utc_ms, close_utc_ms, fitted)
    }

    /// Put the viewport on the wanted frame, unless it is already there.
    ///
    /// Called after everything that can move the frame — a toggle, a store rebuild that learned
    /// where the entry was placed — and never on a rebuild that moved nothing, so a reader who
    /// panned away is not pulled back by a resolver wake.
    fn reframe(&mut self, cx: &mut Context<Self>) {
        let Some((frame, pad)) = self.wanted_frame(cx) else {
            return;
        };
        if self.applied_frame == Some(frame) {
            return;
        }
        self.applied_frame = Some(frame);
        self.panel.update(cx, |panel, pcx| {
            panel.show_time_range(frame.0, frame.1, pad);
            pcx.notify();
        });
    }

    /// Restore the selected trade after navigation, using the same time and price framing as
    /// on open without changing the remembered scale or framing preference.
    fn focus_trade(&mut self, cx: &mut Context<Self>) {
        if self.ticker.is_some() {
            return self.toggle_period(cx);
        }
        // The same frame the window opened on — the fills — so the button and the opening
        // picture agree; ticking the fit switch again widens it.
        self.fit_engaged = false;
        let Some(((start, end), pad)) = self.wanted_frame(cx) else {
            return;
        };
        self.applied_frame = Some((start, end));
        self.panel.update(cx, |panel, pcx| {
            panel.show_time_range(start, end, pad);
            let scale = panel.scale();
            window::restore_price_frame(panel, scale, &self.record, pcx);
        });
        cx.notify();
    }

    /// Close this window on a bare Escape.
    ///
    /// A SECOND way out, never the first: the close button in the header is the affordance, and a
    /// key nobody can see is not one. It exists because this window hides its taskbar button, so
    /// a user whose pointer cannot reach the chrome — a window dragged mostly off-screen, a
    /// display that went away — would otherwise have nothing left.
    ///
    /// Bare Escape only. A modifier held over it is a different gesture; a modified Escape is
    /// left to the bubble-phase hotkey route, where it currently resolves to nothing.
    ///
    /// Args:
    ///     event: The key press.
    ///     window: The window this view is the root of.
    ///     cx: View context.
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key != "escape" || event.keystroke.modifiers.modified() {
            return;
        }
        cx.stop_propagation();
        // An open settings popup takes the key first: the reader pressing Escape over it wants
        // the popup gone, not the window — the same order every popup host in the tab strip keeps.
        if self.settings_open {
            self.set_settings_open(false, cx);
            return;
        }
        // The same call the open cap uses to retire a window, so the `on_release` path that
        // cancels the fetch and drops the market refs still runs.
        window.remove_window();
    }

    /// Read the strategy's saved head and entry-time version once, off the UI thread.
    ///
    /// A trade without a strategy reads nothing. The result repaints the rail; nothing else in
    /// the window depends on it.
    ///
    /// Args:
    ///     buy_utc_ms: Entry instant in Unix UTC milliseconds, on the clock `valid_from` uses.
    ///     cx: View context.
    fn spawn_strategy_lookup(&mut self, buy_utc_ms: i64, cx: &mut Context<Self>) {
        let Some(strategy_id) = self.record.strategy_id else {
            return;
        };
        let core = self.core;
        cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            let lookup = executor
                .spawn(async move { strategy::StrategyLookup::read(core, strategy_id, buy_utc_ms) })
                .await;
            cx.update(|cx| {
                let _ = this.update(cx, |this, cx| {
                    this.strategy_lookup = Some(lookup);
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// Name the trade's strategy once the core's list has arrived, and hand it to the chart.
    ///
    /// Called from the backend observer. Cheap while there is nothing to do: one boolean.
    ///
    /// Args:
    ///     cx: View context.
    fn retry_strategy_name(&mut self, cx: &mut Context<Self>) {
        if !self.strategy_pending {
            return;
        }
        let Some(id) = self.record.strategy_id else {
            self.strategy_pending = false;
            return;
        };
        // The core's own strategy revision, compared BEFORE the list is walked: this runs on every
        // backend notification, the list runs into the thousands, and a core that never connects
        // would otherwise be searched for the window's whole life.
        let backend = self.backend.read(cx);
        let rev = backend
            .session
            .store()
            .core(self.core)
            .map(|core| core.strategies_rev);
        if rev == self.strategies_rev {
            return;
        }
        self.strategies_rev = rev;
        // A list that does not hold this id is NOT a reason to stop: the feed republishes the whole
        // set whenever its signature moves, and a set that is still filling publishes as non-empty,
        // so "not there yet" and "deleted since the trade closed" look identical here. The cost of
        // keeping the door open is one walk per REVISION — the gate above is what makes that cheap
        // — and a deleted strategy simply keeps printing its number, which is the honest answer.
        let Some(name) = strategy_name(backend, self.core, id) else {
            return;
        };
        self.strategy_pending = false;
        // Switched off, the name waits in the store: the switch builds the captions afresh.
        if self.show_labels {
            let labels = std::rc::Rc::new(crate::chartdx::TradeLabels {
                strategy: name,
                detect: self.meta.detect.clone(),
                sell_reason: self.meta.sell_reason.clone(),
            });
            self.panel.update(cx, |panel, pcx| {
                panel.attach_trade_labels(Some(labels), pcx);
            });
        }
        // The rail's strategy block reads `strategy_pending` on render. This view's repaint must
        // not depend on the panel's own notify above reaching the window: state of THIS view
        // changed, so THIS view says so.
        cx.notify();
    }

    /// Store a caption edit this window's own chart menu produced.
    ///
    /// The panel APPLIES such an edit itself and hands the set up for its owner to persist — the
    /// same relay the tab strip and the detached window use. This window is that owner, and it has
    /// no tab spec to put it in: it is not a tab. So the set becomes the DEFAULT of the kind this
    /// window is, which is the only store it has and the same one a ⧉ press from the main chart
    /// writes.
    ///
    /// The honest cost, stated rather than hidden: this window's edit reaches every trade window,
    /// including one already open beside it. A per-window override would need somewhere to live
    /// past the window's own life, and nothing here has one.
    ///
    /// Args:
    ///     cx: View context.
    fn drain_panel_labels(&mut self, cx: &mut Context<Self>) {
        let Some(cfg) = self
            .panel
            .update(cx, |panel, _| panel.take_pending_labels())
        else {
            return;
        };
        self.backend.update(cx, |b, bcx| {
            // `store_chart_labels`, NOT the ⧉ press's `set_chart_labels_default`: that one also
            // SEPARATES the kinds, freezing the tab kinds at Main's current captions. A right-click
            // toggle in this window is not a statement about anybody's tabs.
            if b.layout
                .store_chart_labels(moon_core::config::ChartTabKind::Trade, cfg)
            {
                b.layout_dirty = true;
            }
            // The other trade window reads this default on the next notification; without this it
            // would keep the old captions until something unrelated woke it. It adopts them only
            // while it holds no set of its own — a window whose own menu has been used keeps what
            // that menu applied until it is reopened, exactly as a tab with an override does.
            bcx.notify();
        });
    }

    /// Whether the chart area should show an overlay instead of the chart.
    ///
    /// Returns:
    ///     `true` while there is nothing on the chart worth looking at.
    fn overlays_chart(&self) -> bool {
        match &self.ticker {
            Some(ticker) => !ticker.is_drawn(),
            None => !matches!(self.state, TradeWindowState::Ready { .. }),
        }
    }

    /// Start, or restart, the fetch for this trade's window.
    ///
    /// Three independent guards keep a closed window from acting on a late answer, and all three
    /// are wanted: the entity update fails once the view is gone, the sequence check discards an
    /// answer a newer request has superseded, and the cancel flag is the only one of the three
    /// that stops the network work rather than merely its result.
    ///
    /// Args:
    ///     cx: View context.
    fn fetch(&mut self, cx: &mut Context<Self>) {
        if self.ticker.is_some() {
            return self.read_ticker_candles(cx);
        }
        // The previous request's stretch is not this one's: a fetch that stops early below must
        // leave no stretch for a station pull to read again.
        self.stored_prices_at = None;
        // Resolved exactly ONCE here and carried through `apply` into `publish`, rather than
        // re-resolved in `publish`: `fetch` starts an async REST request whose result reaches
        // `publish` later, and if a core's offset were adopted or changed WHILE that request is in
        // flight, a second independent `Backend::report_axis()` read there could disagree with this
        // one — the downloaded candles would be fetched for one window while the viewport/arrows
        // frame a different one. Re-resolving here on every `fetch` (including a manual Retry) is
        // still intentional: a Retry after the offset was finally measured should use the fresh
        // number, and `fetch` is exactly the point where a NEW request is about to be made.
        let (buy_utc_ms, close_utc_ms) = utc_stamps_ms(
            &self.record,
            &self
                .backend
                .read(cx)
                .report_axis(&crate::chartdx::axes::display_zone()),
        );
        let Some(window) = replay_window_ms(
            buy_utc_ms,
            close_utc_ms,
            moon_core::market::trade_replay::margin_ms(),
        ) else {
            self.state = TradeWindowState::Empty(TradeReplayEmpty::DegenerateWindow);
            cx.notify();
            return;
        };
        let address = match self
            .backend
            .read(cx)
            .session
            .market_source()
            .replay_address(self.core)
        {
            Ok(address) => address,
            // Unlisted venues resolve too: captured tiles and the core provide their prints.
            Err(moon_core::market::ReplayAddressError::NotConnected) => {
                self.state = TradeWindowState::Empty(TradeReplayEmpty::CoreNotConnected);
                cx.notify();
                return;
            }
        };
        // Supersede any request already in flight before arming the new one, or a slow first
        // answer could land after a fast second and overwrite it.
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.sequence = self.sequence.wrapping_add(1);
        let sequence = self.sequence;
        self.state = TradeWindowState::Loading;
        self.framed_this_sequence = false;
        self.chart_gap = moon_core::market::trade_replay::saved_chart::ChartGap::None;
        self.request_stored_prices(address.exchange_key.clone(), &window, sequence, cx);
        cx.notify();

        // Share the core's contract valuation across every replay consumer.
        let tick_value = {
            let backend = self.backend.read(cx);
            backend
                .session
                .market_source()
                .replay_tick_value(self.core, &self.market)
        };
        let (tx, rx) = mpsc::channel();
        worker::request(TradeReplayRequest {
            address,
            market: self.market.clone(),
            window,
            identity: self.identity,
            tick_value,
            ticks: self.load_ticks,
            intent: moon_core::market::trade_replay::ReplayIntent::Chart,
            cancel: self.cancel.clone(),
            reply: tx,
        });
        cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            // One `TradeReplayRequest` streams candle and tick snapshots before the worker
            // drops `reply` — the candle stage, then an optional tick upgrade — so this task
            // receives in a loop rather than once, and the drop (a `RecvError`) is its exit
            // signal, exactly like the view going away is (`this.update` failing below). The
            // receiver travels into the background task and back out each iteration instead of
            // living behind a lock across the await, so the blocking `recv` never holds anything
            // this foreground task still needs between messages.
            let mut rx = rx;
            loop {
                let (returned_rx, received) = executor
                    .spawn(async move {
                        let received = rx.recv();
                        (rx, received)
                    })
                    .await;
                rx = returned_rx;
                let Ok(outcome) = received else {
                    // The worker dropped `reply`: the last answer applied is the request's final
                    // word on the trade's prints.
                    let _ = cx
                        .update(|cx| this.update(cx, |this, cx| this.fetch_settled(sequence, cx)));
                    return;
                };
                let applied =
                    cx.update(|cx| this.update(cx, |this, cx| this.apply(sequence, outcome, cx)));
                // The window closed while this outcome was in flight; nothing left to fold it
                // into, and no later outcome for this sequence has anywhere to land either.
                if applied.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Fold one fetch answer into the window.
    ///
    /// A `fetch` may now deliver up to two answers on the same `sequence` — the candle stage,
    /// then an optional tick upgrade — so this runs once per outcome rather than once per fetch.
    /// [`fold_outcome`] carries every decision that depends on what is already on screen; this
    /// method only carries it out.
    ///
    /// Args:
    ///     sequence: Dispatch counter the answer belongs to.
    ///     outcome: What the worker produced.
    ///     cx: View context.
    fn apply(&mut self, sequence: u64, outcome: TradeReplayOutcome, cx: &mut Context<Self>) {
        // An answer from a superseded request is not wrong, merely stale; dropping it silently is
        // the whole point of the counter.
        if sequence != self.sequence {
            return;
        }
        let fold = fold_outcome(&self.state, self.framed_this_sequence, &outcome);
        if !fold.accept {
            return;
        }
        let gap = moon_core::market::trade_replay::saved_chart::classify(&outcome);
        self.state = match outcome {
            TradeReplayOutcome::Ready(series)
                if series.is_empty()
                    && !matches!(series.tick_status, TickStatus::ArchivePending { .. }) =>
            {
                TradeWindowState::Empty(TradeReplayEmpty::NoDataInWindow)
            }
            TradeReplayOutcome::Ready(series) => {
                let source = series.source;
                // Read off the SERIES, before it is moved, because the series is the only honest
                // answer: it is what the rows actually are. The panel is pinned to one minute and
                // the fetch is one minute, so today this is always 1 — and it stays true rather
                // than merely correct if either ever changes, which is the whole point of not
                // hardcoding the caption. `clamp` makes the conversion total instead of trusting a
                // range: a floor of one minute for anything finer, and no `as` wrap for anything
                // absurdly coarse.
                let tf_min = (series.tf_ms / 60_000).clamp(1, i64::from(u16::MAX)) as u16;
                // Same reasoning, same moment: the caption's four remaining facts are the series'
                // alone to give.
                let tick_status = series.tick_status;
                let thinning = series.thinning;
                let partial = series.partial;
                let focus = series.window.focus_spans();
                let ends =
                    focus.is_split() && series.covered.is_split() && series.covered.covers(&focus);
                let brand = series.venue.map(|venue| venue.brand);
                if fold.restore_candle_mode {
                    self.restore_candle_mode(cx);
                }
                self.publish(series, fold.frame, cx);
                if fold.frame {
                    self.framed_this_sequence = true;
                }
                TradeWindowState::Ready {
                    source,
                    tf_min,
                    tick_status,
                    thinning,
                    partial,
                    ends,
                    brand,
                }
            }
            TradeReplayOutcome::Empty(empty) => TradeWindowState::Empty(empty),
            TradeReplayOutcome::Failed(failure) => {
                // The diagnostic is an English transport fragment and belongs in the log, never in
                // the user's sentence; the window says only that the fetch failed.
                if let TradeReplayFailure::Transient { diagnostic } = &failure {
                    log::warn!("[x] trade replay failed for {}: {diagnostic}", self.market);
                }
                TradeWindowState::Failed(failure)
            }
        };
        self.note_chart_gap(gap, cx);
        cx.notify();
    }

    /// Restore the user's own candle mode once a tick series is about to be drawn.
    ///
    /// `window.rs` forces candles on while no tick series has arrived because a candle replay has
    /// no ticks; a tick series does, so that force's reason is gone and the user's real choice —
    /// including Off, a pure tick chart — comes back.
    ///
    /// Args:
    ///     cx: View context.
    fn restore_candle_mode(&mut self, cx: &mut Context<Self>) {
        // Through the one rule the constructor and the popup use, with ticks declared on screen:
        // the caller is about to publish a tick series, so Off is honoured.
        let view = settings::pinned_candle_view(self.candle_cfg(cx), true);
        self.panel
            .update(cx, |panel, pcx| panel.set_candle_view(Some(view), pcx));
    }

    /// The price scale this window's chart is set to, for its own control to state.
    ///
    /// Read off the PANEL rather than back out of the layout, so the trigger reports what this
    /// chart is actually on. The two agree today, and reading the chart is what keeps them
    /// agreeing if they ever stop.
    ///
    /// Args:
    ///     cx: Application context used to read the panel.
    ///
    /// Returns:
    ///     The configured scale, or `None` for Auto.
    pub(crate) fn scale(&self, cx: &App) -> Option<f32> {
        self.panel.read(cx).scale()
    }

    /// Apply a price scale to THIS window and remember it for every later trade window.
    ///
    /// One value for all of them, same policy as the shared geometry: the user picks a zoom once
    /// and expects that zoom back, including after a restart. `None` is Auto, and writing Auto
    /// stores Auto rather than a sentinel. Display-only, like everything else this window can do:
    /// it changes how the closed trade is drawn and reaches no core.
    ///
    /// The forcing variant is deliberate — see
    /// [`crate::panels::chart::ChartPanel::force_scale`] — so picking the preset already shown
    /// undoes a vertical drag instead of being swallowed as a no-op. The layout is dirtied only
    /// when the stored value actually changed, so re-picking the same step to undo a drag does
    /// not schedule a file write.
    ///
    /// Args:
    ///     pct: The chosen scale, or `None` for Auto.
    ///     cx: View context.
    pub(crate) fn pick_scale(&mut self, pct: Option<f32>, cx: &mut Context<Self>) {
        let pct = crate::controls::remembered_scale(pct);
        self.panel
            .update(cx, |panel, pcx| panel.force_scale(pct, pcx));
        self.backend.update(cx, |b, _| {
            if b.layout.trade_window_scale != pct {
                b.layout.trade_window_scale = pct;
                b.layout_dirty = true;
            }
        });
        cx.notify();
    }

    /// Hand a fetched series to this window's chart, and focus it on the trade on the FIRST
    /// publish of a sequence.
    ///
    /// Args:
    ///     series: The frozen rows.
    ///     first_publish: Whether this is the first publish of the fetch's sequence. `false` is a
    ///         tick upgrade landing on a picture the candle stage already framed — re-running the
    ///         arrows and the viewport would yank back a user who panned while it loaded, so both
    ///         are skipped and only the chart's own rows are replaced.
    ///     cx: View context.
    fn publish(&mut self, series: TradeReplaySeries, first_publish: bool, cx: &mut Context<Self>) {
        // The frame this window wants, by the one rule `reframe` applies later — fitted to the
        // trade or on the fixed context. Skipped entirely on an upgrade: the frame this trade
        // opened on is not recomputed, only reused. The stamps are resolved on the same axis the
        // fetch resolved its own, so the frame and the fetched rows describe the same instants.
        let frame = first_publish.then(|| self.wanted_frame(cx)).flatten();
        if let Some((interval, _)) = frame {
            self.applied_frame = Some(interval);
        }
        // The RAW records, deliberately: correcting them here would double-correct, since B.1
        // (`chartdx/trade_history_sync.rs`) already applies the axis inside
        // `append_trade_history_geometry`.
        let history = first_publish.then(|| self.chart_history(cx));
        self.panel.update(cx, |panel, pcx| {
            panel.attach_trade_replay(Some(std::rc::Rc::new(series)), pcx);
            let Some(history) = history else {
                return;
            };
            // THE ENTRY AND EXIT ARROWS. Owning a `ChartPanel` is not enough on its own: the
            // marker geometry is built during the userdata pass, and that pass only ever sees the
            // trades handed to this layer. The live Report path fills it from the open-request
            // drain, which this window deliberately never touches, so the clicked trade has to be
            // published here or the window shows a chart with nothing marked on it — which is the
            // one thing this whole feature exists to fix.
            panel.publish_trade_history(history, self.prepared_history.exits.clone(), pcx);
            // The viewport is placed on the TRADE — fitted to it by `wanted_frame` — not on the
            // window the rows cover. Those
            // differ on purpose: the fetch is asymmetric by design, so framing it put a short
            // position three quarters of the way to the right while a long one sat centred — two
            // trades, two differently composed pictures, which is the thing the user asked to be
            // made the same everywhere.
            //
            // `FIT_PAD` on each side, so the trade spans half the width. A position longer than
            // the chart's 365-day cap opens anchored at its entry; the exit is a scroll away.
            if let Some(((start_ms, end_ms), pad)) = frame {
                panel.show_time_range(start_ms, end_ms, pad);
            }
        });
        cx.notify();
    }
}

/// Select arrows from the retained snapshot without changing the focused trade or re-reading SQL.
/// The full set stays shared while hidden; the focused record remains present in either mode.
fn visible_history(
    history: &std::rc::Rc<Vec<ChartTradeRecord>>,
    focus: &ChartTradeRecord,
    show_other_trades: bool,
) -> std::rc::Rc<Vec<ChartTradeRecord>> {
    if show_other_trades {
        history.clone()
    } else {
        std::rc::Rc::new(vec![focus.clone()])
    }
}
