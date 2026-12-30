//! An AddToChart tab appears as one chart list but uses a separate `ChartPanel` for each chart.
//! Extracted from `chart_tabs` as an independent view model; shared stack rendering lives in
//! [`super::stack`]. Used by both the tab strip and detached windows ([`super::windows`]).

use std::cell::Cell;
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::*;
use moon_ui::MoonVirtualListScrollHandle;

mod arrival_color;
pub(in crate::chart_tabs) mod detect_cap;
mod rested;

#[cfg(test)]
mod tests;

use super::stack::grid;
use super::stack::{
    COMPACT_STABLE, ChartStackEntry, SlotOwner, apply_setting, chart_stack_card, compare_role,
    force_panels_scale, render_chart_stack, resolve_layout, set_panels_auto_pin,
    set_panels_candle_view, set_panels_chart_graphics, set_panels_chart_labels,
    set_panels_cursor_labels, set_panels_line_labels, set_panels_orderbook_enabled,
    set_panels_price_axis_pos, set_panels_scale, set_panels_show_zone,
    set_panels_time_axis_visible, sync_compare, tile_gutter,
};
use crate::Backend;
use crate::panels::ChartPanel;
use crate::persistence::chart_persist::{PriceAxisPos, StackLayoutMode, StackOrientation};
use moon_core::config::ChartTheme;
use moon_core::session::CoreId;

/// AddToChart tab that appears as one chart list while each chart is architecturally a separate
/// `ChartPanel`/`gpu_canvas`/dirty entity. This avoids the old `ChartPanel -> Container.panes`
/// model, where moving the mouse over one chart repainted every overlay.
pub(crate) struct AddChartStack {
    backend: Entity<Backend>,
    /// Saved sets keep their original address across loans and detachments.
    pub(super) origin_host: String,
    /// Replace the previous strip's subscription when the same stack changes hands.
    pub(super) strip_observer: Option<Subscription>,
    /// The displayed coin is a preset projection until the saved membership is restored.
    pub(super) symbolic: bool,
    /// Group whose Auto rail authorizes actions in every chart owned by this stack.
    workspace_group: String,
    /// Arrival events have no ambient window. Follow the last painted host across detachments.
    arrival_host: Option<AnyWindowHandle>,
    num: u32,
    epoch: f64,
    theme: ChartTheme,
    charts: Vec<ChartStackEntry>,
    scale: Option<f32>,
    /// Per-tab layout mode (Fit/Scroll; `None` = default Fit).
    layout_mode: Option<StackLayoutMode>,
    /// Fit slot height: 0 = stretch, ≥20 = compress. `None` = default.
    layout_height_fit: Option<u16>,
    /// Scroll slot height. `None` = default.
    layout_height_scroll: Option<u16>,
    /// Whether to show order books on this tab's charts (per window). `None` = enabled by default.
    orderbook_enabled: Option<bool>,

    /// Tab candle/trade display settings (`None` = global default).
    candle_view: Option<moon_core::market::CandleViewCfg>,
    /// Tab chart-drawing settings (`None` = the global `layout.chart_graphics` default).
    chart_graphics: Option<moon_core::config::ChartGraphicsCfg>,
    /// Tab chart captions (`None` = the default of the tab's KIND, which for a comparison is a
    /// shipped set of its own rather than Main's; see `moon_core::config::ChartTabKind`).
    chart_labels: Option<moon_core::config::ChartLabelsCfg>,
    /// Captions a panel's own right-click menu produced, on their way to the host that persists
    /// them. See `panels::chart::volume_menu` for why they travel rather than being written here.
    pending_labels: Option<moon_core::config::ChartLabelsCfg>,
    /// Window X scale (px/ms, synchronized with Shift+middle-click; `None` = built-in default).
    /// New charts inherit it, and synchronization applies it to all charts.
    x_ppm: Option<f32>,
    /// Whether to show the management-zone fill (per window). `None` = enabled by default.
    show_zone: Option<bool>,
    /// Whether to auto-pin a chart when placing an order (per window). `None` = disabled by default.
    auto_pin: Option<bool>,
    /// Stack orientation (per window). `None` = default Vertical.
    layout_orientation: Option<StackOrientation>,
    /// Screen divider: how many columns this tab's stack lays its charts out in (per window).
    /// `None` or 1 is the single column the stack always was.
    layout_columns: Option<u8>,
    /// Whether the divider is exact. `None` works up to it as the charts stop fitting.
    layout_columns_exact: Option<bool>,
    /// Smallest slot the divider works to in FIT-stretch, where the mode names no slot size of its
    /// own. `None` uses `grid::DEFAULT_MIN_SLOT`.
    layout_min_slot: Option<u16>,
    /// Size this stack was last PAINTED at, written by the render probe.
    ///
    /// The divider needs to know how much room there is, and only paint knows. A cell rather than
    /// stack state because paint cannot mutate the stack; `with_size_probe` writes it and asks for
    /// ONE repaint when the number actually moved.
    measured: Rc<Cell<Size<Pixels>>>,
    /// Whether an arriving chart flashes its border (per window). `None` = enabled.
    arrival_flash: Option<bool>,
    /// Whether the arrival border takes the core's Settings colour instead of the theme accent
    /// (per window). `None` = accent.
    arrival_core_color: Option<bool>,
    /// Whether the arrival border stays on as a steady stroke after its pulses (per window).
    /// `None` = it ends with them.
    arrival_hold: Option<bool>,
    /// The latest unheld arrival bounds the time a palette change can affect a pulse.
    latest_pulse: Option<Instant>,
    /// Accent and chart ground used for all visible arrival borders.
    frame_colors: Option<(u32, Option<[u8; 3]>)>,
    /// Cap on charts a DETECT may open here (per window). `None` = the built-in default cap;
    /// `Some(0)` = uncapped. Resolved through `detect_cap::resolved_max_charts`.
    max_charts: Option<u16>,
    /// What a detect does at the cap: replace the stalest chart when `Some(true)`, go unshown when
    /// `Some(false)`. `None` = the built-in default, which replaces the stalest chart.
    max_charts_evict: Option<bool>,
    /// Price-axis position (Left/Right/Hide) for stack charts (per window). `None` = default Left.
    price_axis_pos: Option<PriceAxisPos>,
    /// Time-axis visibility for stack charts (per window). `None` = enabled by default.
    time_axis_visible: Option<bool>,
    /// Line-label visibility for stack charts (per window). `None` = enabled by default.
    line_labels: Option<bool>,
    /// Crosshair-label visibility for stack charts (per window). `None` = enabled by default.
    cursor_labels: Option<bool>,
    /// Whether order-book subscriptions are temporarily suspended after the tab remains unfocused
    /// for over five seconds. Effective order book = `orderbook_enabled ∧ !suspended`, preserving
    /// the user's Order book checkbox. Tabs detached into a window are never suspended because the
    /// window maintains its own demand.
    orderbook_suspended: bool,
    /// The kind last pushed down to the panels, so an unchanged one costs nothing.
    pushed_kind: Option<moon_core::config::ChartTabKind>,
    /// Whether this stack has been torn off into its own window.
    ///
    /// Kept here because it decides which of the three DEFAULTS its charts follow, and the panels
    /// cannot see it: the same stack type serves a strip tab and a window, and only the tab
    /// bookkeeping knows which one this is.
    pub(super) detached: bool,
    /// Comparison anchor `(core, market)`: the price-leading chart, locked and positioned left.
    /// `None` disables comparison. Active only in horizontal orientation.
    compare_anchor: Option<(CoreId, String)>,
    /// The chart the pointer last rested on, for the Exchange books panel. See [`rested`].
    rested: Option<(CoreId, String)>,
    /// Broom mode: anchor neighbors show only the order book, hiding chart and price axis.
    compare_orderbook_only: bool,
    /// Whether to retain an empty slot after a chart leaves. Automatic AddToChart tabs reuse the
    /// slot in COMPRESS mode for the next detection. CUSTOM tabs set this false: closing a chart
    /// removes its slot immediately and redistributes neighboring charts according to the layout.
    hold_vacated: bool,
    /// Time of the last open-chart count change (arrival, departure, or slot reuse). This debounces
    /// COMPRESS compaction: empty `vacated` slots collapse only after `COMPACT_STABLE` has elapsed
    /// with a stable chart count. See `compact_vacated_if_stable`.
    last_count_change: Instant,
    /// Whether the roughly 1 Hz COMPRESS-compaction debounce timer is armed. It rearms itself like
    /// Main's idle timer.
    compact_timer_armed: bool,
    /// Scroll handle for the vertical `MoonVirtualList` used by the stack's Scroll mode.
    scroll: MoonVirtualListScrollHandle,
    /// Whether the host presenting this stack is on screen.
    ///
    /// The strip writes it through [`Self::set_scene_visible`]. A direct render — the detached
    /// window, which never receives the dock hook, or this stack painted as the active tab —
    /// stores `true` because paint proves the host is present. Child visibility is this flag
    /// AND [`Self::viewport_visible`], so a range update cannot show a chart under a hidden host.
    host_visible: bool,
    /// Entity ids of children last known to lie in the painted viewport.
    ///
    /// Identities, not indexes: pin reorder, a retained vacated slot, and close/add all renumber
    /// the stack. Geometry writes this set before host visibility is applied, and a hide keeps
    /// it so a later reveal can restore that subset when a cached ancestor skips the range callback.
    viewport_visible: HashSet<EntityId>,
    /// Last host-gated set applied to panels. List measurement can change a panel's own flag.
    applied_visible: HashSet<EntityId>,
}

impl AddChartStack {
    /// Construct one numbered chart stack for a workspace group.
    ///
    /// Args:
    ///     backend: Shared application state and market session.
    ///     workspace_group: Group whose Auto rail authorizes child-chart actions.
    ///     num: Numbered AddToChart or Custom tab identifier.
    ///     epoch: Chart time origin.
    ///     theme: Runtime chart theme.
    ///
    /// Returns:
    ///     An empty stack ready to create group-authorized chart panels.
    pub(super) fn new(
        backend: Entity<Backend>,
        workspace_group: String,
        num: u32,
        epoch: f64,
        theme: ChartTheme,
    ) -> Self {
        Self {
            backend,
            origin_host: crate::persistence::chart_persist::FIRST_HOST.to_owned(),
            strip_observer: None,
            symbolic: false,
            workspace_group,
            arrival_host: None,
            num,
            epoch,
            theme,
            charts: Vec::new(),
            scale: None,
            layout_mode: None,
            layout_height_fit: None,
            layout_height_scroll: None,
            orderbook_enabled: None,
            candle_view: None,
            chart_graphics: None,
            chart_labels: None,
            pending_labels: None,
            x_ppm: None,
            show_zone: None,
            auto_pin: None,
            layout_orientation: None,
            layout_columns: None,
            layout_columns_exact: None,
            layout_min_slot: None,
            measured: Rc::new(Cell::new(Size::default())),
            arrival_flash: None,
            arrival_core_color: None,
            arrival_hold: None,
            latest_pulse: None,
            frame_colors: None,
            max_charts: None,
            max_charts_evict: None,
            price_axis_pos: None,
            time_axis_visible: None,
            line_labels: None,
            cursor_labels: None,
            orderbook_suspended: false,
            pushed_kind: None,
            detached: false,
            compare_anchor: None,
            rested: None,
            compare_orderbook_only: false,
            hold_vacated: true,
            last_count_change: Instant::now(),
            compact_timer_armed: false,
            scroll: MoonVirtualListScrollHandle::new(),
            host_visible: true,
            viewport_visible: HashSet::new(),
            applied_visible: HashSet::new(),
        }
    }

    /// Record an open-chart count change (arrival, departure, or slot reuse), restarting the
    /// COMPRESS-compaction debounce interval that requires five stable seconds before collapsing
    /// empty slots.
    fn touch_count_change(&mut self) {
        self.last_count_change = Instant::now();
    }

    /// Arrival notifications can run outside the window. Only core colours need a contrast
    /// check against the actual chart ground, including any applicable Settings preview.
    fn arrival_colors(&self, cx: &App) -> (u32, Option<[u8; 3]>) {
        let backend = self.backend.read(cx);
        let effective = backend.appearance_at(Some(&self.workspace_group), self.arrival_host);
        let accent = effective.look.palette(cx).accent;
        let background = self
            .arrival_core_color
            .unwrap_or(false)
            .then(|| effective.chart_theme().bg);
        (accent, background)
    }

    /// Hand the arrival stamp and the tab's chosen border look to slot `i`'s chart for its own-pass
    /// flash: the core's colour where readable when the tab asks for it, the accent otherwise.
    ///
    /// Nothing here notifies or schedules a timer. The earlier version repainted the stack at
    /// 10 Hz for 2.6 s (and before that, every vblank), and each repaint re-rendered every
    /// `ChartPanel` in the tab. The chart's own pass is driven by the vsync clock regardless, so
    /// the flash now costs presents instead of view renders — measured over seven live arrivals,
    /// `chart_render` did not move at all.
    ///
    /// Not free, and worth knowing before adding more of these: a present is a WINDOW present, so
    /// every sibling canvas in that window re-runs its own pass, text shaping included.
    ///
    /// Gated HERE rather than in `ChartPanel::set_arrival_pulse`, and deliberately NOT beside the
    /// process-wide `MOON_ARRIVAL_FLASH` switch in `chartdx::render_state`: that one is a
    /// measurement kill switch and belongs where a flash becomes state, while this is a property of
    /// a TAB, which the panel cannot see — the same `ChartPanel` type serves Main, which flashes
    /// nothing at all. This is the one place a tab's charts start a flash, so the single check
    /// covers all three arrival paths.
    fn flash_arrival(&mut self, i: usize, cx: &mut Context<Self>) {
        if !self.arrival_flash_on() {
            return;
        }
        let Some(entry) = self.charts.get(i) else {
            return;
        };
        let at = entry.arrived_at;
        let (accent, background) = self.arrival_colors(cx);
        // A hidden slot can receive a different look and return to the last visible one
        // before a draw. The visible stamp then no longer describes the entire stack.
        let hold = self.arrival_hold.unwrap_or(false);
        self.frame_colors = if !hold && self.latest_pulse.is_none() {
            Some((accent, background))
        } else {
            self.frame_colors.filter(|old| *old == (accent, background))
        };
        if !hold {
            self.latest_pulse = self.latest_pulse.max(Some(at));
        }
        let color = if let Some(background) = background {
            let backend = self.backend.read(cx);
            let core_color = crate::core_color::core_color(&backend.config.servers, entry.core);
            arrival_color::arrival_color(core_color, background, accent)
        } else {
            accent
        };
        entry
            .panel
            .clone()
            .update(cx, |p, _| p.set_arrival_pulse(Some(at), color, hold));
    }

    /// Whether an arriving chart on this tab flashes its border. Unset means it does, which is what
    /// every tab did before the setting existed.
    fn arrival_flash_on(&self) -> bool {
        self.arrival_flash.unwrap_or(true)
    }

    pub(crate) fn arrival_flash(&self) -> Option<bool> {
        self.arrival_flash
    }

    /// The arrival border's two looks as stored: `(core colour, stays visible)`. Unset means off.
    pub(crate) fn arrival_frame(&self) -> (Option<bool>, Option<bool>) {
        (self.arrival_core_color, self.arrival_hold)
    }

    /// Reuse the original stamps so a colour change never restarts the pulse animation.
    fn refresh_arrivals(&mut self, cx: &mut Context<Self>) {
        for i in 0..self.charts.len() {
            if !self.charts[i].vacated {
                self.flash_arrival(i, cx);
            }
        }
    }

    /// Set how the arrival border looks: in the core's colour, and staying on after the pulses.
    ///
    /// Re-applied to every chart already here, from each one's own arrival stamp: a held stroke the
    /// reader just switched off must leave now, not on the next detect, and one switched on must
    /// appear on the charts that are already there. The panel treats a re-armed old stamp as one
    /// settling present when the hold is on, and as nothing at all when it is off, so this costs
    /// at most one overlay frame per chart, once per click.
    pub(crate) fn set_arrival_frame(
        &mut self,
        core_color: Option<bool>,
        hold: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        if self.arrival_core_color == core_color && self.arrival_hold == hold {
            return;
        }
        self.arrival_core_color = core_color;
        self.arrival_hold = hold;
        self.refresh_arrivals(cx);
        // Notifies for the reason `set_arrival_flash` does: a detached window's open ⚙ repaints
        // only when its stack says so.
        cx.notify();
    }

    /// Set whether arriving charts flash, clearing pulsing and steady borders when switched off.
    ///
    /// The clear is load-bearing: with the hold on, arrival state survives the pulse window, so
    /// disabling the setting must also remove borders on charts that already settled. Switching it
    /// back on with the hold set brings those borders back the same way — a held stroke is a look
    /// of the charts that are here, not only of the next arrival.
    pub(crate) fn set_arrival_flash(&mut self, on: Option<bool>, cx: &mut Context<Self>) {
        if self.arrival_flash == on {
            return;
        }
        self.arrival_flash = on;
        if !self.arrival_flash_on() {
            self.latest_pulse = None;
            self.frame_colors = None;
            let accent = moon_ui::MoonPalette::active(cx).accent;
            for entry in &self.charts {
                entry
                    .panel
                    .clone()
                    .update(cx, |p, _| p.set_arrival_pulse(None, accent, false));
            }
        } else if self.arrival_hold.unwrap_or(false) {
            self.refresh_arrivals(cx);
        }
        // A ⧉ press from the tab strip writes into a detached window's stack.
        // That window repaints only when its stack says so —
        // without this its open ⚙ would keep showing the old tick. Once per user action, not per
        // frame.
        cx.notify();
    }

    pub(crate) fn max_charts(&self) -> Option<u16> {
        self.max_charts
    }

    /// Main's detect switch, which a numbered tab does not have: it receives its detects by
    /// number. Exists only for the macro that dispatches every setting to either stack type;
    /// `StackSetting::applies_to` keeps the value away from here.
    pub(crate) fn set_main_detects(&mut self, _on: Option<bool>, _cx: &mut Context<Self>) {}

    pub(crate) fn max_charts_evict(&self) -> Option<bool> {
        self.max_charts_evict
    }

    /// Set the detect cap and what happens at it.
    ///
    /// Deliberately closes NOTHING when the cap is lowered below what is already open: the cap
    /// governs what a detect may open, and trimming here would close charts the user is watching
    /// the moment a digit is typed. The excess then leaves as those charts expire or are evicted
    /// by later detects — which, for charts a strategy asked to keep forever, means it does not
    /// leave on its own at all.
    /// Clamped HERE rather than only where the field is typed, because a value can also arrive from
    /// a hand-edited `charts.json`. Notifies for the reason `set_arrival_flash` does.
    pub(crate) fn set_max_charts(
        &mut self,
        max: Option<u16>,
        evict: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        let max = max.map(|m| m.min(super::layout_popup::MAX_CHARTS_MAX));
        if self.max_charts == max && self.max_charts_evict == evict {
            return;
        }
        self.max_charts = max;
        self.max_charts_evict = evict;
        cx.notify();
    }

    pub(crate) fn layout_columns(&self) -> (Option<u8>, Option<bool>, Option<u16>) {
        (
            self.layout_columns,
            self.layout_columns_exact,
            self.layout_min_slot,
        )
    }

    /// Set the screen divider, whether it is exact, and the minimum slot it works to.
    ///
    /// The three travel together because none of them means anything alone: a divider with no
    /// policy has no layout, and a minimum with no divider has nothing to divide.
    pub(crate) fn set_layout_columns(
        &mut self,
        columns: Option<u8>,
        exact: Option<bool>,
        min_slot: Option<u16>,
        cx: &mut Context<Self>,
    ) {
        let columns = columns.map(|c| c.clamp(1, super::stack::grid::MAX_COLUMNS));
        // Clamped HERE and not only where the field is typed: a value can also arrive from a
        // hand-edited `charts.json`, and a minimum outside the size fields' own range would divide
        // the stack by a number nothing on screen could have asked for.
        let min_slot =
            min_slot.map(|m| m.clamp(super::layout_popup::MIN_H, super::layout_popup::MAX_H));
        if self.layout_columns == columns
            && self.layout_columns_exact == exact
            && self.layout_min_slot == min_slot
        {
            return;
        }
        self.layout_columns = columns;
        self.layout_columns_exact = exact;
        self.layout_min_slot = min_slot;
        cx.notify();
    }

    /// This stack's divider settings, as one `Copy` value the size probe can carry into paint.
    fn grid_cfg(&self) -> grid::GridCfg {
        grid::GridCfg {
            columns: self.layout_columns,
            exact: self.layout_columns_exact,
            min_slot: self.layout_min_slot,
            broom: self.compare_orderbook_only,
            orderbook: self.effective_orderbook(),
        }
    }

    /// How many columns this stack lays out in right now, at the size it was last painted.
    fn effective_columns(&self, count: usize, horizontal: bool, cfg_h: f32) -> usize {
        let measured = self.measured.get();
        grid::columns_for(
            self.grid_cfg(),
            (f32::from(measured.width), f32::from(measured.height)),
            count,
            horizontal,
            cfg_h,
        )
    }

    /// Arm the roughly 1 Hz COMPRESS-compaction debounce timer if needed. It ticks while charts
    /// exist and rearms itself in the callback. Composition/layout events start it, not render.
    /// Patterned after `MainChartStack::arm_idle_timer`.
    fn arm_compact_timer(&mut self, cx: &mut Context<Self>) {
        if self.compact_timer_armed || self.charts.is_empty() {
            return;
        }
        self.compact_timer_armed = true;
        cx.spawn(async move |this, cx| {
            let executor = cx.update(|cx| cx.background_executor().clone());
            executor.timer(Duration::from_secs(1)).await;
            let _ = cx.update(|cx| {
                this.update(cx, |this, cx| {
                    crate::diag::bump(&crate::diag::COMPACT_TICK);
                    this.compact_timer_armed = false;
                    this.compact_vacated_if_stable(cx);
                    this.arm_compact_timer(cx);
                })
                .is_ok()
            });
        })
        .detach();
    }

    /// In COMPRESS mode, remove retained empty slots after the open-chart count stays unchanged for
    /// `COMPACT_STABLE`, allowing remaining charts to expand into the freed space. A no-op in other
    /// modes and on custom tabs.
    fn compact_vacated_if_stable(&mut self, cx: &mut Context<Self>) {
        let (_, compress, _) = resolve_layout(
            self.layout_mode,
            self.layout_height_fit,
            self.layout_height_scroll,
        );
        if !compress || !self.hold_vacated || self.last_count_change.elapsed() < COMPACT_STABLE {
            return;
        }
        let before = self.charts.len();
        self.charts.retain(|e| !e.vacated);
        if self.charts.len() != before {
            self.sync_compare(cx);
            cx.notify();
        }
    }

    /// Configure whether a custom tab retains empty slots; disabling retention redistributes the
    /// remaining charts as soon as one closes.
    pub(crate) fn set_hold_vacated(&mut self, hold: bool) {
        self.hold_vacated = hold;
    }

    /// Which kind's defaults this stack's charts follow — one of the three TAB kinds.
    pub(crate) fn default_kind(&self) -> moon_core::config::ChartTabKind {
        moon_core::config::ChartTabKind::of(self.detached, self.compare_anchor.is_some())
    }

    /// Record that this stack now lives in its own window, or has come back to the strip.
    ///
    /// Called by the tab bookkeeping on detach, on repin, and when a detached window is restored at
    /// startup. It changes which default the charts follow, so it pushes the answer down.
    pub(crate) fn set_detached(&mut self, detached: bool, cx: &mut Context<Self>) {
        if self.detached == detached {
            return;
        }
        self.detached = detached;
        self.sync_default_kind(cx);
    }

    /// Tell every chart which default it follows now.
    ///
    /// Gated on a real change: this is called from `sync_compare`, which the panel observer runs on
    /// EVERY panel notification, and leasing every chart entity there to tell it what it already
    /// knows is exactly the kind of per-notification cost this project measures away. `pushed_kind`
    /// is the last answer handed out, so a new chart added afterwards is covered by the constructor
    /// taking the kind directly.
    fn sync_default_kind(&mut self, cx: &mut Context<Self>) {
        let kind = self.default_kind();
        if self.pushed_kind == Some(kind) {
            return;
        }
        self.pushed_kind = Some(kind);
        for entry in &self.charts {
            entry
                .panel
                .update(cx, |panel, pcx| panel.set_default_kind(kind, pcx));
        }
    }

    pub(crate) fn compare_anchor(&self) -> Option<(CoreId, String)> {
        self.compare_anchor.clone()
    }

    pub(crate) fn compare_orderbook_only(&self) -> bool {
        self.compare_orderbook_only
    }

    /// Restore comparison state from `charts.json` (anchor plus broom mode) and apply it.
    ///
    /// Call it after the charts are in: an anchor naming none of them is dropped.
    pub(crate) fn restore_compare(
        &mut self,
        anchor: Option<(CoreId, String)>,
        orderbook_only: bool,
        cx: &mut Context<Self>,
    ) {
        self.compare_anchor = anchor;
        self.compare_orderbook_only = orderbook_only;
        self.sync_compare(cx);
    }

    /// Make `lead` the anchor and the leftmost chart, as pressing its lock does.
    pub(super) fn lead_compare(
        &mut self,
        lead: (CoreId, String),
        orderbook_only: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(at) = self.charts.iter().position(|entry| entry.is(&lead)) {
            self.charts[..=at].rotate_right(1);
        }
        self.restore_compare(Some(lead), orderbook_only, cx);
    }

    /// Synchronize comparison mode: consume lock/broom clicks (change or remove the anchor, move it
    /// left, or toggle order-book-only), then impose the shared Y window and flags on panels.
    /// Comparison is disabled in vertical orientation.
    fn sync_compare(&mut self, cx: &mut Context<Self>) {
        sync_compare(
            &mut self.charts,
            &mut self.compare_anchor,
            &mut self.compare_orderbook_only,
            self.layout_orientation,
            cx,
        );
        // The lock is what makes this a comparison, so putting it on or taking it off changes which
        // default these charts follow. This is the one path both do go through.
        self.sync_default_kind(cx);
    }

    /// Show a market on a panel AND point that panel's durable trade history at it.
    ///
    /// The two belong together: the closed-trade arrows are drawn from the durable history, so a
    /// panel that shows a market without a history target has an empty record set and draws nothing
    /// — the graphics popup's trade-kind checkboxes then filter a set that was never loaded. Main
    /// requests its own history in `MainChartStack::open_or_focus`, which is where a tab that opens
    /// a market explicitly does it.
    ///
    /// `track_history_scope`, NOT `apply_history_scope`: a tile put on screen by a detect is showing
    /// the live edge, and the focusing variant would jump it to the newest closed trade and leave it
    /// there permanently. The scope is always `Default` (every closed trade for this exact target):
    /// a Report-refined scope belongs to the Main chart a Report row opens, not to a stack tile.
    ///
    /// Args:
    ///     panel: Panel that will show the market.
    ///     core: Core the market belongs to.
    ///     market: Canonical market name.
    ///     ttl_ms: Idle lifetime for an automatically added chart.
    ///     cx: Stack context.
    fn show_market_with_history(
        panel: &Entity<ChartPanel>,
        core: CoreId,
        market: &str,
        ttl_ms: f64,
        cx: &mut Context<Self>,
    ) {
        panel.update(cx, |panel, pcx| {
            panel.add_coin(core, market, ttl_ms, pcx);
            // Re-requesting the same target is nearly free: the request is dropped once the load has
            // settled, and rate-limited while it is failing — which is what keeps a TTL-extending
            // re-add, the common case on a busy detect feed, from starting a second read.
            panel.track_history_scope(core, market.to_string(), pcx);
        });
    }

    /// Open a market the USER asked for: coin search, a custom tab, a detached window's own field.
    ///
    /// Uncapped by design — the detect cap governs the feed, not what the reader explicitly opens.
    /// Detects come through [`Self::add_detect_coin`] instead.
    pub(super) fn add_coin(
        &mut self,
        core: CoreId,
        market: &str,
        ttl_ms: f64,
        cx: &mut Context<Self>,
    ) {
        self.open_coin(core, market, ttl_ms, SlotOwner::Reader, cx);
    }

    /// Put a market on this stack: extend a live chart's TTL, take back a held slot, or build a new
    /// panel. The two entry points above differ only in what they check BEFORE calling this.
    fn open_coin(
        &mut self,
        core: CoreId,
        market: &str,
        ttl_ms: f64,
        owner: SlotOwner,
        cx: &mut Context<Self>,
    ) {
        let (_, compress, _) = resolve_layout(
            self.layout_mode,
            self.layout_height_fit,
            self.layout_height_scroll,
        );

        // Extend the TTL when this chart already exists.
        if let Some(i) = self
            .charts
            .iter()
            .position(|e| e.core == core && e.market == market)
        {
            if self.charts[i].vacated {
                self.charts[i].vacated = false;
                self.charts[i].arrived_at = Instant::now();
                self.touch_count_change(); // The chart reopened, so reset the debounce interval.
                self.flash_arrival(i, cx);
            }
            // The latest arrival owns the slot: opening a detected market by hand takes it out of
            // the cap's reach, and a detect on a hand-opened one hands it back.
            self.charts[i].owner = owner;
            let panel = self.charts[i].panel.clone();
            Self::show_market_with_history(&panel, core, market, ttl_ms, cx);
            cx.notify();
            return;
        }

        // In COMPRESS mode, automatic AddToChart tabs place a new chart in the FIRST retained empty
        // slot without moving or resizing neighbors. Custom tabs set `hold_vacated = false` and do
        // not use this path.
        if compress
            && self.hold_vacated
            && let Some(i) = self.charts.iter().position(|e| e.vacated)
        {
            self.charts[i].core = core;
            self.charts[i].market = market.to_string();
            self.charts[i].arrived_at = Instant::now();
            self.charts[i].vacated = false;
            self.charts[i].owner = owner;
            self.touch_count_change(); // A chart reused an empty slot; reset the debounce.
            self.flash_arrival(i, cx);
            let panel = self.charts[i].panel.clone();
            Self::show_market_with_history(&panel, core, market, ttl_ms, cx);
            cx.notify();
            return;
        }

        // Append a new chart; render sorting raises pinned charts in FIT-stretch mode.
        let backend = self.backend.clone();
        let workspace_group = self.workspace_group.clone();
        let num = self.num;
        let epoch = self.epoch;
        let theme = self.theme.clone();
        let kind = self.default_kind();
        let panel = cx
            .new(|cx| ChartPanel::new_addto(backend, workspace_group, num, epoch, theme, kind, cx));
        // Repaint the stack after any panel change, including a pin toggle: empty-panel pruning and
        // sorting pinned charts to the top happen during render.
        cx.observe(&panel, |this, panel, cx| {
            // Captions a panel's own menu edited: carried one link further, to the host that owns
            // the tab spec. See `panels::chart::volume_menu`.
            if let Some(cfg) = panel.update(cx, |panel, _| panel.take_pending_labels()) {
                this.pending_labels = Some(cfg);
            }
            this.prune_or_hold(cx);
            this.sync_compare(cx);
            cx.notify();
        })
        .detach();
        self.configure_chart(&panel, cx);
        Self::show_market_with_history(&panel, core, market, ttl_ms, cx);
        self.charts
            .push(ChartStackEntry::new(core, market.to_string(), panel, owner));
        self.touch_count_change(); // A new chart appeared; reset the debounce interval.
        self.arm_compact_timer(cx); // Start the compaction timer if it is not already armed.
        self.flash_arrival(self.charts.len() - 1, cx); // Flash the border on the new slot.
        // In comparison mode, a new ticker immediately receives eligibility and the anchor's
        // shared Y window.
        self.sync_compare(cx);
        cx.notify();
    }

    /// Share all display defaults without coupling a scene pane to live history and expiry.
    fn configure_chart(&self, panel: &Entity<ChartPanel>, cx: &mut Context<Self>) {
        let scale = self.scale;
        if scale.is_some() {
            panel.update(cx, |panel, pcx| panel.set_scale(scale, pcx));
        }
        // Honor the effective order-book state, including the suspension gate: a new chart must not
        // subscribe while the tab is suspended or the Order book checkbox is cleared.
        panel.update(cx, |panel, pcx| {
            panel.set_orderbook_enabled(self.effective_orderbook(), pcx)
        });

        if let Some(sz) = self.show_zone {
            panel.update(cx, |panel, pcx| panel.set_show_zone(sz, pcx));
        }
        if let Some(ap) = self.auto_pin {
            panel.update(cx, |panel, pcx| panel.set_auto_pin(ap, pcx));
        }
        panel.update(cx, |panel, pcx| {
            panel.set_price_axis_pos(self.price_axis_pos.unwrap_or_default(), pcx)
        });
        panel.update(cx, |panel, pcx| {
            panel.set_time_axis_visible(self.time_axis_visible.unwrap_or(true), pcx)
        });
        panel.update(cx, |panel, pcx| {
            panel.set_line_labels(self.line_labels.unwrap_or(true), pcx)
        });
        panel.update(cx, |panel, pcx| {
            panel.set_cursor_labels(self.cursor_labels.unwrap_or(true), pcx)
        });
        {
            let cv = self.candle_view;
            panel.update(cx, |panel, pcx| panel.set_candle_view(cv, pcx));
        }
        {
            let cg = self.chart_graphics;
            panel.update(cx, |panel, pcx| panel.set_chart_graphics(cg, pcx));
        }
        if self.chart_labels.is_some() {
            let cl = self.chart_labels.clone();
            panel.update(cx, |panel, pcx| panel.set_chart_labels(cl, pcx));
        }
        if self.x_ppm.is_some() {
            let ppm = self.x_ppm;
            panel.update(cx, |panel, _| panel.set_default_x_ppm(ppm));
        }
    }

    /// Scene stacks have no arrivals, leases, compaction timers or persistence observers.
    pub(super) fn show_preview(&mut self, panes: Vec<ChartStackEntry>, cx: &mut Context<Self>) {
        for pane in &panes {
            self.configure_chart(&pane.panel, cx);
        }
        self.charts = panes;
        self.apply_viewport_visibility(cx);
        cx.notify();
    }

    /// Handle any empty chart panel, whether a chart was explicitly closed or its TTL expired.
    /// - **FIT-stretch / Scroll**: remove empty panels immediately; pinning and render-time sorting
    ///   provide stability.
    /// - **COMPRESS (Fit + pixels)**: retain the slot as `vacated`, preserving neighbor positions
    ///   and sizes but clearing its arrival border. Clear ALL slots only when every slot is empty,
    ///   restoring the default height.
    fn prune_or_hold(&mut self, cx: &mut Context<Self>) -> bool {
        let (_, compress, _) = resolve_layout(
            self.layout_mode,
            self.layout_height_fit,
            self.layout_height_scroll,
        );
        // Remove empty panels immediately in FIT-stretch/Scroll or on a custom tab
        // (`hold_vacated = false`), redistributing neighbors. Only automatic AddToChart tabs in
        // COMPRESS mode retain a slot.
        if !compress || !self.hold_vacated {
            let before = self.charts.len();
            self.charts.retain(|e| e.panel.read(cx).pane_count() > 0);
            return self.charts.len() != before;
        }
        let mut changed = false;
        for e in self.charts.iter_mut() {
            let empty = e.panel.read(cx).pane_count() == 0;
            if empty != e.vacated {
                e.vacated = empty;
                if empty {
                    let accent = moon_ui::MoonPalette::active(cx).accent;
                    e.panel
                        .update(cx, |panel, _| panel.set_arrival_pulse(None, accent, false));
                }
                changed = true;
            }
        }
        if !self.charts.is_empty() && self.charts.iter().all(|e| e.vacated) {
            self.charts.clear();
            changed = true;
        }
        if changed {
            // A chart disappeared and its slot became empty, changing the open count. Reset the
            // debounce so retained empty slots collapse only after five stable seconds.
            self.touch_count_change();
        }
        changed
    }

    /// Every chart panel this stack holds, vacated slots included (they simply publish nothing).
    pub(crate) fn chart_panels(&self) -> impl Iterator<Item = &Entity<ChartPanel>> {
        self.charts.iter().map(|entry| &entry.panel)
    }

    pub(crate) fn pane_count(&self, cx: &App) -> usize {
        self.charts
            .iter()
            .filter(|entry| entry.panel.read(cx).pane_count() > 0)
            .count()
    }

    /// Step time zoom on every chart in this stack.
    pub(crate) fn super_zoom(&mut self, zoom_in: bool, cx: &mut Context<Self>) {
        for entry in &self.charts {
            entry.panel.update(cx, |p, pcx| p.super_zoom(zoom_in, pcx));
        }
    }

    pub(crate) fn scale(&self) -> Option<f32> {
        self.scale
    }

    pub(crate) fn set_scale(&mut self, pct: Option<f32>, cx: &mut Context<Self>) {
        apply_setting(&mut self.scale, pct, &self.charts, cx, |c, cx| {
            set_panels_scale(c, pct, cx)
        });
    }

    /// Apply a price scale as a COMMAND: reaches every panel even when the stored choice is what
    /// it already was. The dropdown and the Scale hotkeys go through here; `set_scale` stays the
    /// setter for restores, where an unchanged value really is nothing to do.
    pub(crate) fn force_scale(&mut self, pct: Option<f32>, cx: &mut Context<Self>) {
        self.scale = pct;
        force_panels_scale(&self.charts, pct, cx);
        cx.notify();
    }

    /// Moonbot's "Center chart" on every chart in this stack.
    pub(crate) fn center_on_price(&mut self, cx: &mut Context<Self>) {
        for entry in &self.charts {
            entry.panel.update(cx, |p, pcx| p.center_on_price(pcx));
        }
    }

    pub(crate) fn orderbook_enabled(&self) -> Option<bool> {
        self.orderbook_enabled
    }

    /// Effective order book = the user's checkbox (`None` → enabled) AND not focus-suspended.
    fn effective_orderbook(&self) -> bool {
        self.orderbook_enabled.unwrap_or(true) && !self.orderbook_suspended
    }

    /// Enable or disable order books for every stack chart (per window), honoring the suspension
    /// gate.
    pub(crate) fn set_orderbook_enabled(&mut self, enabled: Option<bool>, cx: &mut Context<Self>) {
        if self.orderbook_enabled == enabled {
            return;
        }
        self.orderbook_enabled = enabled;
        set_panels_orderbook_enabled(&self.charts, self.effective_orderbook(), cx);
        cx.notify();
    }

    /// Suspend or resume order-book subscriptions according to tab focus. Custom tabs unsubscribe
    /// after more than five seconds away and resume on return. This does not change the user's
    /// Order book checkbox.
    pub(crate) fn set_orderbook_suspended(&mut self, suspended: bool, cx: &mut Context<Self>) {
        if self.orderbook_suspended == suspended {
            return;
        }
        self.orderbook_suspended = suspended;
        set_panels_orderbook_enabled(&self.charts, self.effective_orderbook(), cx);
        cx.notify();
    }

    pub(crate) fn show_zone(&self) -> Option<bool> {
        self.show_zone
    }

    /// Enable or disable the management-zone fill for every stack chart (per window).
    pub(crate) fn set_show_zone(&mut self, show: Option<bool>, cx: &mut Context<Self>) {
        apply_setting(&mut self.show_zone, show, &self.charts, cx, |c, cx| {
            set_panels_show_zone(c, show.unwrap_or(true), cx)
        });
    }

    pub(crate) fn auto_pin(&self) -> Option<bool> {
        self.auto_pin
    }

    pub(crate) fn price_axis_pos(&self) -> Option<PriceAxisPos> {
        self.price_axis_pos
    }

    /// Set the price-axis position (Left/Right/Hide) for every stack chart (per window).
    pub(crate) fn set_price_axis_pos(&mut self, pos: Option<PriceAxisPos>, cx: &mut Context<Self>) {
        apply_setting(&mut self.price_axis_pos, pos, &self.charts, cx, |c, cx| {
            set_panels_price_axis_pos(c, pos.unwrap_or_default(), cx)
        });
    }

    pub(crate) fn time_axis_visible(&self) -> Option<bool> {
        self.time_axis_visible
    }

    /// Set time-axis visibility for every stack chart (per window).
    pub(crate) fn set_time_axis_visible(&mut self, visible: Option<bool>, cx: &mut Context<Self>) {
        apply_setting(
            &mut self.time_axis_visible,
            visible,
            &self.charts,
            cx,
            |c, cx| set_panels_time_axis_visible(c, visible.unwrap_or(true), cx),
        );
    }

    pub(crate) fn line_labels(&self) -> Option<bool> {
        self.line_labels
    }

    /// Set line-label visibility for every stack chart (per window).
    pub(crate) fn set_line_labels(&mut self, show: Option<bool>, cx: &mut Context<Self>) {
        apply_setting(&mut self.line_labels, show, &self.charts, cx, |c, cx| {
            set_panels_line_labels(c, show.unwrap_or(true), cx)
        });
    }

    pub(crate) fn cursor_labels(&self) -> Option<bool> {
        self.cursor_labels
    }

    /// Set crosshair-label visibility for every stack chart (per window).
    pub(crate) fn set_cursor_labels(&mut self, show: Option<bool>, cx: &mut Context<Self>) {
        apply_setting(&mut self.cursor_labels, show, &self.charts, cx, |c, cx| {
            set_panels_cursor_labels(c, show.unwrap_or(true), cx)
        });
    }

    pub(crate) fn candle_view(&self) -> Option<moon_core::market::CandleViewCfg> {
        self.candle_view
    }

    pub(crate) fn chart_graphics(&self) -> Option<moon_core::config::ChartGraphicsCfg> {
        self.chart_graphics
    }

    pub(crate) fn chart_labels(&self) -> Option<moon_core::config::ChartLabelsCfg> {
        self.chart_labels.clone()
    }

    pub(crate) fn x_ppm(&self) -> Option<f32> {
        self.x_ppm
    }

    /// Store the window X scale for new charts; when `apply` is true, apply it to all open charts
    /// for Shift+middle-click synchronization. No charts exist yet during startup seeding.
    pub(crate) fn set_x_ppm(&mut self, ppm: Option<f32>, apply: bool, cx: &mut Context<Self>) {
        self.x_ppm = ppm;
        for e in &self.charts {
            e.panel.update(cx, |p, pcx| {
                p.set_default_x_ppm(ppm);
                if apply && let Some(v) = ppm {
                    p.apply_x_ppm(v, pcx);
                }
            });
        }
        if apply {
            cx.notify();
        }
    }

    /// Set candle/trade display settings for every stack chart (per window).
    pub(crate) fn set_candle_view(
        &mut self,
        cfg: Option<moon_core::market::CandleViewCfg>,
        cx: &mut Context<Self>,
    ) {
        apply_setting(&mut self.candle_view, cfg, &self.charts, cx, |c, cx| {
            set_panels_candle_view(c, cfg, cx)
        });
    }

    /// Set chart-drawing settings for every stack chart (per window).
    pub(crate) fn set_chart_graphics(
        &mut self,
        cfg: Option<moon_core::config::ChartGraphicsCfg>,
        cx: &mut Context<Self>,
    ) {
        apply_setting(&mut self.chart_graphics, cfg, &self.charts, cx, |c, cx| {
            set_panels_chart_graphics(c, cfg, cx)
        });
    }

    /// Take the captions a panel's right-click menu produced, for the host to persist.
    pub(crate) fn take_pending_labels(&mut self) -> Option<moon_core::config::ChartLabelsCfg> {
        self.pending_labels.take()
    }

    /// Set chart captions for every stack chart (per window).
    pub(crate) fn set_chart_labels(
        &mut self,
        cfg: Option<moon_core::config::ChartLabelsCfg>,
        cx: &mut Context<Self>,
    ) {
        apply_setting(
            &mut self.chart_labels,
            cfg.clone(),
            &self.charts,
            cx,
            |c, cx| set_panels_chart_labels(c, cfg, cx),
        );
    }

    /// Enable or disable automatic pinning on order for every stack chart (per window).
    pub(crate) fn set_auto_pin(&mut self, on: Option<bool>, cx: &mut Context<Self>) {
        apply_setting(&mut self.auto_pin, on, &self.charts, cx, |c, cx| {
            set_panels_auto_pin(c, on.unwrap_or(false), cx)
        });
    }

    pub(crate) fn layout_orientation(&self) -> Option<StackOrientation> {
        self.layout_orientation
    }

    /// Change stack orientation (per window), rebuilding the current display.
    pub(crate) fn set_orientation(
        &mut self,
        orientation: Option<StackOrientation>,
        cx: &mut Context<Self>,
    ) {
        if self.layout_orientation == orientation {
            return;
        }
        self.layout_orientation = orientation;
        // Orientation controls comparison availability; vertical mode disables the lock.
        self.sync_compare(cx);
        cx.notify();
    }

    pub(crate) fn layout_mode(&self) -> Option<StackLayoutMode> {
        self.layout_mode
    }

    pub(crate) fn layout_height_fit(&self) -> Option<u16> {
        self.layout_height_fit
    }

    pub(crate) fn layout_height_scroll(&self) -> Option<u16> {
        self.layout_height_scroll
    }

    /// Apply the per-tab layout (mode plus separate Fit/Scroll heights) to this stack.
    pub(crate) fn set_layout(
        &mut self,
        mode: Option<StackLayoutMode>,
        height_fit: Option<u16>,
        height_scroll: Option<u16>,
        cx: &mut Context<Self>,
    ) {
        if self.layout_mode == mode
            && self.layout_height_fit == height_fit
            && self.layout_height_scroll == height_scroll
        {
            return;
        }
        self.layout_mode = mode;
        self.layout_height_fit = height_fit;
        self.layout_height_scroll = height_scroll;
        // Slots are retained only in COMPRESS mode. Remove empty slots when switching modes so
        // FIT-stretch and Scroll do not show empty tiles.
        let (_, compress, _) = resolve_layout(mode, height_fit, height_scroll);
        if !compress {
            self.charts.retain(|e| !e.vacated);
        } else {
            self.arm_compact_timer(cx);
        }
        cx.notify();
    }

    /// Current stack ticker list `(core, market)` for custom-tab persistence, excluding empty or
    /// vacated slots.
    pub(crate) fn coins(&self, cx: &App) -> Vec<(CoreId, String)> {
        self.charts
            .iter()
            .filter(|e| e.is_live(cx))
            .map(|e| (e.core, e.market.clone()))
            .collect()
    }

    /// Pin ONE stack chart, addressed by the market it shows.
    ///
    /// For a chart joining a tab whose charts are all pinned — a comparison gaining another venue.
    /// [`Self::pin_all`] would do it too, and would also re-pin every OTHER chart on the tab,
    /// including any the reader had deliberately unpinned. This one touches the chart the click
    /// named and nothing else.
    pub(crate) fn pin_coin(&self, core: CoreId, market: &str, cx: &mut Context<Self>) {
        if let Some(e) = self
            .charts
            .iter()
            .find(|e| e.core == core && e.market == market)
        {
            e.panel.update(cx, |p, pcx| p.ensure_pinned(pcx));
        }
    }

    /// Pin every stack chart so charts on a custom tab start pinned.
    pub(crate) fn pin_all(&mut self, cx: &mut Context<Self>) {
        for e in &self.charts {
            e.panel.update(cx, |p, pcx| p.ensure_pinned(pcx));
        }
    }

    /// Record whether the host is showing this stack, and propagate a real change.
    ///
    /// An unchanged value returns immediately. A hide forces every child off and keeps
    /// [`Self::viewport_visible`]. A reveal turns on only the nonvacated children in that set.
    /// Children the viewport has not seen yet stay off until render or the next prepaint.
    ///
    /// Args:
    ///     visible: Whether the host currently presents this stack.
    ///     cx: Stack context used to update child panels.
    ///
    /// Returns:
    ///     Nothing; an unchanged host flag leaves child visibility and viewport membership
    ///     untouched.
    pub(super) fn set_scene_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.host_visible == visible {
            return;
        }
        self.host_visible = visible;
        self.apply_viewport_visibility(cx);
    }

    /// Replace viewport membership from one reported display range, then push host-gated visibility.
    ///
    /// Membership is derived before `host_visible` is consulted and is stored even when the host
    /// is hidden. An empty range clears the set. A hidden host therefore cannot be switched back
    /// on by this callback.
    ///
    /// Args:
    ///     range: Display indexes the virtual list currently paints. Empty means the list has no rows.
    ///     render_order: Real chart indexes in the order the list paints them.
    ///     cx: Stack context used to update child panels.
    ///
    /// Returns:
    ///     Nothing. A child is on only when the host is showing, the slot is not vacated, and its
    ///     entity id is in the range.
    fn sync_stack_visible_ordered(
        &mut self,
        range: Range<usize>,
        render_order: &[usize],
        cx: &mut Context<Self>,
    ) {
        let mut viewport = HashSet::with_capacity(range.len());
        for (display_ix, &real_ix) in render_order.iter().enumerate() {
            if !range.contains(&display_ix) {
                continue;
            }
            if let Some(entry) = self.charts.get(real_ix).filter(|entry| !entry.vacated) {
                viewport.insert(entry.panel.entity_id());
            }
        }
        self.viewport_visible = viewport;
        self.apply_viewport_visibility(cx);
    }

    /// Remember every nonvacated child as viewport membership, without pushing visibility.
    ///
    /// FIT and COMPRESS show all children. Both scroll orientations report their subset via
    /// [`Self::sync_stack_visible_ordered`].
    fn remember_mounted_children(&mut self) {
        self.viewport_visible.clear();
        for entry in &self.charts {
            if !entry.vacated {
                self.viewport_visible.insert(entry.panel.entity_id());
            }
        }
    }

    /// Restore every child after layout, but publish only changes to the visible command targets.
    fn apply_viewport_visibility(&mut self, cx: &mut Context<Self>) {
        let mut applied = HashSet::new();
        for entry in &self.charts {
            let id = entry.panel.entity_id();
            let visible =
                self.host_visible && !entry.vacated && self.viewport_visible.contains(&id);
            if visible {
                applied.insert(id);
            }
            entry
                .panel
                .update(cx, |panel, pcx| panel.set_stack_visible(visible, pcx));
        }
        if self.applied_visible != applied {
            self.applied_visible = applied;
            cx.notify();
        }
    }

    /// Close every chart of a core that changed market (MoonBot 7.73 N11 `MarketChanged`).
    ///
    /// Each shows a market the core no longer has. The panels empty themselves and the stack's
    /// usual pruning removes or holds their slots, as when the user closes one; a custom tab's
    /// observer then re-persists its coin list without them.
    ///
    /// Args:
    ///     core: The core whose market changed.
    ///     cx: Stack context.
    ///
    /// Returns:
    ///     Whether a chart closed.
    pub(crate) fn close_core(&mut self, core: CoreId, cx: &mut Context<Self>) -> bool {
        let mut closed = false;
        for entry in &self.charts {
            if entry.core == core && entry.is_live(cx) {
                entry
                    .panel
                    .update(cx, |panel, pcx| panel.close_all_panes(pcx));
                closed = true;
            }
        }
        if closed {
            self.prune_or_hold(cx);
            self.sync_compare(cx);
            cx.notify();
        }
        closed
    }

    pub(crate) fn close_all_panes(&mut self, cx: &mut Context<Self>) {
        for entry in &self.charts {
            entry
                .panel
                .update(cx, |panel, pcx| panel.close_all_panes(pcx));
        }
        self.charts.clear();
        self.sync_compare(cx);
        cx.notify();
    }
}

impl Render for AddChartStack {
    /// Renders every Add/Custom chart as a labelled, guttered stack tile.
    ///
    /// These stacks have no fullscreen mode, so their shared card helper always retains the
    /// separator and never needs the Main stack's position note. Paint stores `host_visible`
    /// because a rendered stack is on screen, including a detached window that never receives
    /// the dock hook. Both scroll orientations keep the last reported range.
    /// FIT and COMPRESS record the mounted set for a later reveal.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Paint means this host is on screen, detached window included. Store the flag only:
        // `set_scene_visible` would mark every remembered child visible from inside render.
        self.host_visible = true;
        self.arrival_host = Some(window.window_handle());
        crate::diag::bump(&crate::diag::ADD_STACK_RENDER);
        let _render_us = crate::diag::scope(&crate::diag::ADD_STACK_RENDER_US);
        let palette = moon_ui::MoonPalette::active(cx);
        if self.charts.is_empty() {
            self.viewport_visible.clear();
            self.applied_visible.clear();
            // The cover is not optional here: a detached window has `Root=NoFill` and no own
            // pass, so without it the white window backing shows through. Only the mark on it
            // follows the switch, and both come from one builder so that cannot be got wrong.
            let logo = crate::chart_tabs::empty_logo(&self.backend.read(cx).layout);
            let empty = crate::design::empty_cover(
                cx,
                palette.chart_bg,
                logo.then_some(crate::design::EMPTY_STACK_LOGO_W),
            )
            .into_any_element();
            // Measured here too: a window resized while the tab holds no charts would otherwise
            // leave a stale size behind, and the first frame WITH charts would divide by it.
            // An empty stack divides nothing, so the probe only RECORDS here: the number it would
            // derive is 1 either way, and the charts that arrive later notify on their own.
            return super::stack::with_size_probe(
                empty,
                self.measured.clone(),
                cx.entity(),
                1,
                |_| 1,
            );
        }

        // Check the stack once while any pulse can still be visible. After the last one
        // settles, only a held border needs the colour or contrast work.
        self.latest_pulse = self
            .latest_pulse
            .filter(|at| crate::chartdx::arrival_alpha(Some(at.elapsed()), false).is_some());
        if self.arrival_flash_on()
            && (self.arrival_hold.unwrap_or(false) || self.latest_pulse.is_some())
        {
            let colors = self.arrival_colors(cx);
            if self.frame_colors.replace(colors) != Some(colors) {
                self.refresh_arrivals(cx);
            }
        }

        // Stack layout comes from the tab (FIT/SCROLL/COMPRESS plus height), otherwise the global
        // default. IMPORTANT: chart slots are TRANSPARENT. The own pass (combo/order book) is a
        // `GpuCanvasLayer::UnderScene` layer beneath the scene; any opaque `.bg()` above the slot
        // covers it. The border serves as the separator.
        let (scroll, compress, cfg_h) = resolve_layout(
            self.layout_mode,
            self.layout_height_fit,
            self.layout_height_scroll,
        );
        // Cluster pinned charts at the top ONLY outside COMPRESS, where slots are positionally
        // stable. This is a read-only render order; render does not mutate `self.charts`.
        let mut render_order: Vec<usize> = (0..self.charts.len()).collect();
        if !compress {
            render_order.sort_by_key(|&ix| !self.charts[ix].panel.read(cx).is_pinned());
        }
        let count = self.charts.len();
        let border = rgb(palette.border);
        let base_id = format!("add-chart-stack-{}", self.num);
        let horizontal = self
            .layout_orientation
            .unwrap_or(StackOrientation::Vertical)
            .is_horizontal();
        // Scroll layouts have a single visibility writer at prepaint, even when
        // horizontal scrolling keeps every child mounted.
        if !scroll || compress {
            self.remember_mounted_children();
            self.apply_viewport_visibility(cx);
        }
        let entity = cx.entity();
        let p = palette;
        let title_size = crate::design::t_body(cx);
        let tokens = moon_ui::MoonTheme::active_tokens(cx);
        let order: Rc<[usize]> = render_order.into();
        let visible_order = order.clone();
        let panel_order = order.clone();
        let tile_order = order.clone();
        let role_order = order;
        let on_visible_range = cx.processor(move |this, range: Range<usize>, _window, cx| {
            this.sync_stack_visible_ordered(range, &visible_order, cx);
        });
        let columns = self.effective_columns(count, horizontal, cfg_h);
        let measured = self.measured.clone();
        let stack = render_chart_stack(
            &base_id,
            self,
            entity,
            count,
            scroll,
            compress,
            horizontal,
            cfg_h,
            columns,
            &self.scroll,
            border,
            // An empty retained COMPRESS slot maps to `None`, so render shows a transparent tile.
            move |s, ix| {
                let &real_ix = panel_order.get(ix)?;
                s.charts
                    .get(real_ix)
                    .filter(|e| !e.vacated)
                    .map(|e| e.panel.clone())
            },
            move |s, ix, panel, size, flex, min_w, horizontal, border, _ent| {
                let real_ix = tile_order.get(ix).copied().unwrap_or(ix);
                let (id, label) = match s.charts.get(real_ix) {
                    Some(e) => (
                        format!("add-chart-stack-tile-{}-{}-{}", s.num, e.core, e.market),
                        e.market.clone(),
                    ),
                    None => (
                        format!("add-chart-stack-tile-{}-{ix}", s.num),
                        "Chart".to_string(),
                    ),
                };
                // Add/Custom stacks have no fullscreen mode and need no position note, since each
                // tile already carries its own market name. The gutter still goes through the
                // shared decision: a tab holding a single chart — the ordinary state of a fresh
                // Add tab opened by one detect — would otherwise carry a permanent empty strip
                // under it.
                let mut tile = chart_stack_card(
                    SharedString::from(id),
                    label,
                    panel,
                    p,
                    border,
                    title_size,
                    &tokens,
                    tile_gutter(false, s.charts.len()),
                    None,
                    // These stacks mark no tile as selected.
                    false,
                );
                // Fill width/height across the axis. Along the axis, use flex with a cap (COMPRESS
                // down to size), fixed size without flex, or stretch (FIT). Horizontal uses the X
                // axis (width); vertical uses the Y axis (height).
                tile = if horizontal {
                    tile.h_full()
                } else {
                    tile.w_full()
                };
                if flex {
                    tile = tile.flex_1();
                    let m = min_w.unwrap_or(0.0);
                    tile = if horizontal {
                        tile.min_w(px(m))
                    } else {
                        tile.min_h(px(m))
                    };
                    if let Some(v) = size {
                        tile = if horizontal {
                            tile.max_w(px(v))
                        } else {
                            tile.max_h(px(v))
                        };
                    }
                } else if let Some(v) = size {
                    // Fixed WITHOUT shrinking (`min = max = v`): in SCROLL, tiles overflow the
                    // container and activate scrolling.
                    tile = if horizontal {
                        tile.w(px(v)).min_w(px(v))
                    } else {
                        tile.h(px(v)).min_h(px(v))
                    };
                }
                // The arrival flash is NOT a child here any more: it is drawn by the chart's own
                // pass (`chartdx::render_state`, `set_arrival_pulse`). A GPUI element would have to
                // be repainted, and repainting this stack re-renders every `ChartPanel` in it.
                tile.into_any_element()
            },
            move |s, ix| {
                let real_ix = role_order.get(ix).copied().unwrap_or(ix);
                compare_role(
                    &s.charts,
                    &s.compare_anchor,
                    s.compare_orderbook_only,
                    real_ix,
                )
            },
            Some(Box::new(on_visible_range)),
        );
        // The divider is the only thing here that needs a measured size, so the probe rides along
        // with the stack rather than being wired through every caller.
        let probe_cfg = self.grid_cfg();
        super::stack::with_size_probe(stack, measured, cx.entity(), columns, move |size| {
            grid::columns_for(
                probe_cfg,
                (f32::from(size.width), f32::from(size.height)),
                count,
                horizontal,
                cfg_h,
            )
        })
    }
}
