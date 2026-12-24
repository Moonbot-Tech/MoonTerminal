//! Custom chart tab strip ported from the egui chart tabs: Main plus AddToChart-N.
//! It owns active-tab selection without automatically switching on a detect, chart double-click
//! routing to Main, and detaching tabs into OS windows when Classic owns the workspace. Auto keeps
//! its chart tabs inside the group window. The center `DockArea` panel contains this strip and the
//! active `ChartPanel`; detects, orders, and lower tabs are separate dock panels.
//!
//! The detached-tab OS-window subsystem, including detach, restore, repin, persistence, and
//! `DetachedChartHost`, lives in [`windows`].

mod add_stack;
// `pub(crate)` because Backend queues a detached window's ⧉ press as `ApplyAllRequest`.
pub(crate) mod apply_all;
pub(crate) mod apply_row;
// `pub(crate)` because the Screener's Levels tab opens the same popup on Main's rows.
pub(crate) mod auto_figures_popup;
mod books;
mod candle_popup;
mod graphics_popup;
mod history_popup;
mod volumes_popup;
// `pub(crate)` because the header price ticker reuses `search` and `render_popup`.
pub(crate) mod coin_search;
mod common;
mod custom;
mod detached_host;
pub(crate) use detached_host::DetachedChartHost;
mod fig_tools;
mod ingest;
mod labels_popup;
mod layout_popup;
mod lite;
pub(crate) use lite::lite_preview;
mod main_stack;
mod popup_slot;
pub(crate) mod presets;
mod screen_target;
mod settings;
mod sig;
mod stack;
mod strip;
mod strip_fit;
pub(crate) use strip::TabStep;
#[cfg(test)]
mod tests;
mod windows;

use std::collections::HashMap;

pub(crate) use add_stack::AddChartStack;
use common::LayoutPopupHost;
pub(crate) use common::seg_row;
// The chart popups' step lists, for the trade window's own popup: it offers the same steps the
// main chart does, so a value picked in either place lands on a segment in the other.
pub(crate) use candle_popup::OUTLINES as CANDLE_OUTLINES;
pub(crate) use graphics_popup::{ROW_W as POPUP_ROW_W, nearest};
pub(crate) use history_popup::{ARROW_SCALES, CONNECTOR_PX};
pub(crate) use main_stack::{MainChartStack, crowd_cards, crowd_rule_for_run, empty_logo};
use popup_slot::ChartPopup;
use sig::chart_tabs_sig;

use crate::chart_tabs::candle_popup::CandlePopupHost as _;
use crate::chart_tabs::labels_popup::LabelsPopupHost as _;
use crate::persistence::chart_persist::StackLayoutMode;

use gpui::*;
use moon_ui::{
    MoonBackgroundPolicy, MoonInputEvent, MoonInputState, Panel, PanelEvent, PanelState,
};
use rust_i18n::t;

use crate::Backend;
use crate::backend::CompareWith;
use crate::persistence::chart_persist;
use moon_core::config::{ChartBucket, ChartTheme, WorkspaceMode};
use moon_core::market::MarketLabel;
use moon_core::session::CoreId;

/// One full chart with its price axis and order book, at the standard scroll slot height.
pub(crate) const CHART_SLOT_SIZE: (f32, f32) = (
    stack::COMPARE_ANCHOR_MIN_W,
    stack::DEFAULT_SCROLL_HEIGHT as f32,
);

/// Maximum candidates inspected while preserving a Main chart's market across Auto cores.
const AUTO_MARKET_SEARCH_LIMIT: usize = 256;

/// Return the concrete Auto core that may retarget one group's Main chart.
///
/// Args:
///     backend: Shared state holding persisted mode and validated workspace selection.
///     group: Group whose chart controller consumes the selection.
///
/// Returns:
///     A live selected core in Auto mode, or `None` for Classic and Auto Overview.
fn auto_workspace_chart_core(backend: &Backend, group: &str) -> Option<CoreId> {
    (backend.workspace_mode(group) == WorkspaceMode::AutoTrading)
        .then(|| backend.valid_auto_workspace_core(group))
        .flatten()
}

/// Resolve the market universe one tab's coin field may search.
///
/// Auto binds the whole window to one core, so Main and custom tabs narrow to it instead of
/// offering the group. The narrowing is expressed as a bucket rather than filtered further down
/// because the bucket is also the suggestion cache key: a scope living outside it would keep
/// serving the previous core's suggestions for the rest of that cache's lifetime.
///
/// Args:
///     active: Tab currently owning the coin field.
///     auto_core: Concrete Auto rail selection, or `None` for Classic and Auto Overview.
///
/// Returns:
///     The bucket to search, or `None` for the whole group.
fn coin_search_bucket(active: &Tab, auto_core: Option<CoreId>) -> Option<ChartBucket> {
    match active {
        Tab::Main | Tab::Custom(..) => auto_core.map(ChartBucket::Core),
        Tab::Add(_, bucket) => Some(bucket.clone()),
    }
}

/// Drop accumulated coin checkboxes that fall outside the current search scope, in place.
///
/// The dropdown accumulates a selection across separate searches, so a rail move would otherwise
/// carry invisible markets of the previous core into "Open in new tab" — and into the footer count,
/// which reads the raw selection length.
///
/// Prunes in place and reports whether it removed anything, because the caller sits on the
/// feed-drain path: the steady state is "nothing to prune", and that state must allocate nothing.
///
/// Args:
///     selected: Currently accumulated core and market pairs, pruned in place.
///     scope_core: Concrete Auto core owning the search, or `None` when the group is in scope.
///
/// Returns:
///     `true` when at least one pair was dropped; an unscoped search never drops any.
fn prune_coin_selection_to_scope(
    selected: &mut Vec<(CoreId, String)>,
    scope_core: Option<CoreId>,
) -> bool {
    let Some(scope_core) = scope_core else {
        return false;
    };
    if !selected.iter().any(|(core, _)| *core != scope_core) {
        return false;
    }
    selected.retain(|(core, _)| *core == scope_core);
    true
}

/// Retry identity for one unresolved Auto chart target.
type AutoWorkspaceChartAttempt = (CoreId, Option<(CoreId, String)>);

/// Tracks only successfully applied Auto targets while deduplicating unresolved retries.
#[derive(Debug, Default)]
struct AutoWorkspaceChartState {
    applied_core: Option<CoreId>,
    last_attempt: Option<AutoWorkspaceChartAttempt>,
}

impl AutoWorkspaceChartState {
    /// Seed startup state from the restored Auto selection and actual Main target.
    ///
    /// Args:
    ///     selected_core: Concrete Auto core restored for the owning group.
    ///     current_target: Actual restored Main target, if Main has an active chart.
    ///
    /// Returns:
    ///     A tracker with no pending market-resolution attempt.
    fn seeded(selected_core: Option<CoreId>, current_target: Option<(CoreId, String)>) -> Self {
        Self {
            applied_core: selected_core.filter(|selected| {
                current_target
                    .as_ref()
                    .is_some_and(|(current, _)| current == selected)
            }),
            last_attempt: None,
        }
    }

    /// Return a concrete target only for a new or newly resolvable attempt.
    ///
    /// Args:
    ///     next: Current concrete Auto selection, or `None` for Classic/Overview.
    ///     current_target: Current Main core and market, included so an initially empty Main retries.
    ///
    /// Returns:
    ///     The concrete target to resolve. An unchanged successful target or identical failed
    ///     attempt returns `None`.
    fn candidate(
        &mut self,
        next: Option<CoreId>,
        current_target: Option<(CoreId, String)>,
    ) -> Option<CoreId> {
        let Some(target_core) = next else {
            self.applied_core = None;
            self.last_attempt = None;
            return None;
        };
        let main_matches = current_target
            .as_ref()
            .is_some_and(|(current_core, _)| *current_core == target_core);
        if self.applied_core == Some(target_core) && main_matches {
            self.last_attempt = None;
            return None;
        }
        if !main_matches {
            self.applied_core = None;
        }
        let attempt = (target_core, current_target);
        if self.last_attempt.as_ref() == Some(&attempt) {
            return None;
        }
        self.last_attempt = Some(attempt);
        Some(target_core)
    }

    /// A coalesced reconnect may reuse catalog counters, but its event still re-arms a failed lookup.
    fn catalog_changed(&mut self) {
        self.last_attempt = None;
    }

    /// Commit a target only after Main has accepted its resolved market.
    ///
    /// Args:
    ///     core: Concrete Auto core now represented by Main.
    ///
    /// Returns:
    ///     Nothing; the successful core suppresses focus-only repeats.
    fn commit(&mut self, core: CoreId) {
        self.applied_core = Some(core);
        self.last_attempt = None;
    }
}

/// Pick the target-core market that best preserves the current Main instrument.
///
/// Args:
///     current_market: Canonical market name on the current core.
///     current_label: Catalog-backed coin and quote for that market.
///     candidates: Target-core market names paired with labels from the same market source.
///
/// Returns:
///     Exact market-name availability first, then the same match key and quote, then the same
///     match key alone. `None` leaves the chart unchanged.
fn preferred_auto_workspace_market(
    current_market: &str,
    current_label: &MarketLabel,
    candidates: &[(String, MarketLabel)],
) -> Option<String> {
    if let Some((market, _)) = candidates
        .iter()
        .find(|(market, _)| market == current_market)
    {
        return Some(market.clone());
    }
    let match_key = current_label.match_key();
    candidates
        .iter()
        .find(|(_, label)| {
            label.match_key() == match_key && label.quote.eq_ignore_ascii_case(&current_label.quote)
        })
        .or_else(|| {
            candidates
                .iter()
                .find(|(_, label)| label.match_key() == match_key)
        })
        .map(|(market, _)| market.clone())
}

/// Return the chart-tab strip height in pixels.
/// This must equal `MoonTabStrip`'s tab height (`fit_height(28, 13, 7.5)` in `tab.rs`) so UI and
/// font scaling cannot desynchronize the strip and underline from the tabs. With the default
/// `ui = 1` and `font_delta = 2`, it returns the former constant value of 30.
pub(super) fn chart_tab_strip_h(cx: &App) -> f32 {
    crate::design::tab_strip_h_value(cx)
}

/// Identity of a chart tab, ported from egui's `ContainerKind`.
/// `Main` owns the Main stack; `Add(number, bucket)` identifies an AddToChart tab whose bucket
/// groups core charts as per-core, shared, or named-link collections.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Tab {
    Main,
    Add(u32, ChartBucket),
    /// User-created tab built from multi-market selection by Open in New Tab.
    /// It shares the `(number, bucket)` shape with `Add`, uses numbers starting at
    /// `CUSTOM_NUM_BASE`, persists through `custom_coins` specs, and is not populated by detect ingest.
    Custom(u32, ChartBucket),
}

/// Base number for custom tabs, kept above AddToChart detect numbers so their
/// `(number, bucket)` identities cannot collide.
const CUSTOM_NUM_BASE: u32 = 100_000;

pub struct ChartTabs {
    backend: Entity<Backend>,
    group: String,
    epoch: f64,
    theme: ChartTheme,
    /// Main charts: multiple markets as separate `ChartPanel` entries with one active fullscreen.
    main: Entity<MainChartStack>,
    /// AddToChart tabs as `(number, bucket, chart stack)`, sorted by `(number, bucket)`.
    add: Vec<(u32, ChartBucket, Entity<AddChartStack>)>,
    /// Custom tabs from multi-market selection, using the same tuple shape.
    /// Specs persist them while detect ingest does not populate them; `custom_labels` stores labels.
    custom: Vec<(u32, ChartBucket, Entity<AddChartStack>)>,
    /// Custom-tab labels by tab number for display in the strip.
    custom_labels: HashMap<u32, String>,
    /// Next custom-tab number.
    next_custom_num: u32,
    /// Markets checked in the search dropdown for Open in New Tab, each once, in the order they
    /// were checked: the new tab places its charts in that order and saves it.
    coin_selected: Vec<(CoreId, String)>,
    /// Coin rows of the search dropdown whose core list the user has flipped open or shut.
    ///
    /// Holds what was TOGGLED away from the default, not what is open, so a freshly opened list
    /// needs no seeding; see `controls::coin_search::group_is_open`.
    coin_expanded: std::collections::HashSet<crate::controls::coin_search::CoinGroupKey>,
    /// Order-book gate generation by custom-tab number, invalidating stale five-second suspend
    /// timers so only the latest leave/return/leave cycle applies.
    custom_gate_gen: HashMap<u32, u64>,
    /// Tabs detached into their own OS windows, retained so closing a window can repin its panel
    /// and new detects for the same number continue reaching it.
    detached: Vec<(u32, ChartBucket, Entity<AddChartStack>)>,
    /// Active tab.
    active: Tab,
    /// Whether this Charts panel is the front dock tab.
    ///
    /// Separate from the inner-tab flag above. `Panel::set_active` is the dock host's visibility
    /// hook; keyboard focus is not occlusion. Starts shown, so the frame before the dock announces
    /// a change still prepares the active chart. Detached windows are not gated by this flag.
    host_visible: bool,
    /// Space needed above and below the plot by a visible sibling book's chrome.
    book_insets: [f32; 2],
    /// Number of markets already seen while each `(number, bucket)` tab was active.
    /// The badge is `pane_count - seen`; active tabs catch up and hide it, while inactive tabs
    /// retain their seen count so new detects increase the badge.
    seen: HashMap<(u32, ChartBucket), usize>,
    /// Per-core cursor of processed AddToChart detects.
    add_seq: HashMap<CoreId, u64>,
    /// Signature of inputs that change the tab strip: AddToChart detects, split configuration,
    /// and explicit requests to open a market on Main.
    last_sig: u64,
    /// Last default-setting press this strip has already applied to its own stacks.
    last_defaults_rev: u64,
    /// The ⧉ press this host has armed but not yet performed. See [`apply_row`].
    apply_press: apply_row::ApplyPress,

    /// Successfully applied Auto chart target plus one deduplicated unresolved retry identity.
    ///
    /// Construction seeds `applied_core` only when the actual restored Main target already belongs
    /// to the selected core. A mismatched or absent Main remains pending for catalog resolution.
    /// Classic and Overview are both `None`; later concrete selection changes are explicit.
    auto_workspace_chart_state: AutoWorkspaceChartState,
    /// Last observed toolbar `price_scale_rev`; a larger revision applies the selected scale only
    /// to the active panel, while unchanged revisions mirror the active tab's displayed scale.
    last_scale_rev: u64,
    /// Last observed time-axis hotkey revision, including requests for other groups.
    last_super_zoom_rev: u64,
    /// Last observed `switch_charts_rev`; only a larger revision addressed to this group advances
    /// the Main stack's active chart, exactly once.
    last_switch_charts_rev: u64,
    /// Last observed `close_all_charts_rev`; a larger revision closes the Main stack.
    last_close_all_charts_rev: u64,
    /// Last processed `Backend::market_switch_seq`; see [`Self::sync_market_switch_closes`].
    last_market_switch_seq: u64,
    /// Last observed `center_chart_rev`; a larger revision centres every chart this group holds.
    last_center_chart_rev: u64,
    /// Last observed `close_active_chart_rev`; a larger revision closes Main's active chart.
    last_close_active_chart_rev: u64,
    /// Last observed `chart_x_sync_rev`; Shift+middle-click in this window applies the scale to all
    /// its stacks and persists `layout.chart_x_ppm_by_group`, exactly once.
    last_x_sync_rev: u64,
    /// Detached tabs pending restoration from `charts.json`; regular Add tabs start empty for
    /// ingest, while Custom tabs seed from their specs. The constructor begins restoration and
    /// defers actual OS-window creation through `cx.defer`.
    restore_pending: Vec<(u32, ChartBucket, chart_persist::WinGeom, Option<f32>)>,
    /// Group-window handle used by backend observers that lack `&mut Window`; opening, activating,
    /// and restoring detached windows must happen outside `render()`.
    window_handle: AnyWindowHandle,
    focus: FocusHandle,
    /// Persistent parent of the active chart stack, independent of the dock's focus handle.
    body_focus: FocusHandle,
    /// The ONE overlay this strip is showing: ⚙ layout, candles, graphics, labels, the armed
    /// tool's defaults panel, or the market-match list.
    ///
    /// One slot rather than a flag each, so opening any of them closes the rest; the popups need no
    /// separate OS window because chart text renders below the regular GPUI scene. What a labels
    /// module PRINTS is edited in its own dialog, which owns its state for as long as it is up.
    popup: popup_slot::PopupSlot,
    /// Fit-mode height field.
    layout_fit_input: Entity<MoonInputState>,
    /// Scroll-mode height field.
    layout_scroll_input: Entity<MoonInputState>,
    /// Detect-cap field, shown in the layout popup on tabs detects actually reach.
    layout_max_charts_input: Entity<MoonInputState>,
    /// Minimum-slot field of the screen divider, shown only in FIT-stretch.
    layout_min_slot_input: Entity<MoonInputState>,
    /// Order-book width field of the chart-graphics popup.
    book_width_input: Entity<MoonInputState>,
    /// Custom-tab name field, shown only for `Custom` in the layout popup.
    custom_name_input: Entity<MoonInputState>,
    /// Per-window market-search input in the tab strip; available markets depend on the active
    /// tab's cores.
    coin_input: Entity<MoonInputState>,
    /// Current market-input text mirrored from `coin_input` on `Change`.
    coin_query: String,
    /// Which list the coin dropdown shows while the field is empty.
    ///
    /// Reset on OPEN rather than on every way the popup can close, for the reason
    /// `open_coin_popup` states about the expanded rows: opening is the one funnel.
    coin_tab: crate::controls::coin_search::CoinTab,
    /// Lite repaint bookkeeping for the strip's right cluster (`chrome::lite::LiteHost`).
    lite: crate::chrome::lite::LiteHost,
    /// The drawing state the strip was last asked to show (`fig_tools::follow_fig_state`).
    fig_seen: fig_tools::FigState,
    /// What the last frame measured for the strip's foldable buttons.
    strip_room: strip_fit::StripRoom,
}

impl ChartTabs {
    /// Construct a group's chart-tab controller and restore its persisted chart presentation.
    ///
    /// Args:
    ///     backend: Shared application state and persistence handles.
    ///     group: Main window group owned by this tab controller.
    ///     focus_open: Optional core and market to open initially in Main.
    ///     epoch: Chart time origin passed to child stacks.
    ///     theme: Runtime chart palette and rendering theme.
    ///     window: Owning GPUI window used by tab controls and restored child windows.
    ///     cx: Entity context used to create children and retain observers.
    ///
    /// Returns:
    ///     A ready tab controller with process and durable state wired to its children.
    pub fn new(
        backend: Entity<Backend>,
        group: String,
        focus_open: Option<(CoreId, String)>,
        epoch: f64,
        theme: ChartTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let main = cx.new(|cx| {
            MainChartStack::new(
                backend.clone(),
                group.clone(),
                focus_open,
                epoch,
                theme.clone(),
                cx,
            )
        });
        let initial_sig = chart_tabs_sig(backend.read(cx), &group);
        let fig_seen = fig_tools::FigState::read(backend.read(cx));
        let initial_auto_workspace_core = auto_workspace_chart_core(backend.read(cx), &group);
        let initial_main_target = main.read(cx).active_target(cx);
        let initial_x_sync_rev = backend.read(cx).chart_x_sync_rev;
        // A new tab controller must not replay a zoom key pressed before it existed.
        let initial_super_zoom_rev = backend.read(cx).super_zoom_rev;
        // Nor a Center chart press: replaying one would resume live on the new window's charts and
        // republish that into the application-wide Live flag, clearing a Pause set before it opened.
        let initial_center_chart_rev = backend.read(cx).center_chart_rev;
        let initial_market_switch_seq = backend.read(cx).market_switch_seq();
        // Nor a scale pick addressed to a group of the same name: the consumer now FORCES the
        // scale, so a replay would drop the manual Y view of every fresh panel on creation.
        let initial_scale_rev = backend.read(cx).price_scale_rev;
        #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
        {
            if let Some(main_handle) = main.read(cx).debug_data_handle(cx) {
                backend.update(cx, |b, _| {
                    b.register_debug_main_chart(group.clone(), main_handle);
                });
            }
        }
        // Load Main scale (`number == 0`) and this group's detached tabs from `charts.json`.
        // Constructor-deferred restoration leaves Add tabs empty for ingest and seeds Custom from specs.
        #[allow(clippy::type_complexity)]
        let (
            main_scale,
            main_layout,
            main_orderbook,
            main_show_zone,
            main_auto_pin,
            main_axis_pos,
            main_time_axis,
            main_line_labels,
            main_cursor_labels,
            main_candle_view,
            main_chart_graphics,
            main_chart_labels,
            main_grid,
            restore_pending,
        ): (
            Option<f32>,
            (Option<StackLayoutMode>, Option<u16>, Option<u16>),
            Option<bool>,
            Option<bool>,
            Option<bool>,
            Option<chart_persist::PriceAxisPos>,
            Option<bool>,
            Option<bool>,
            Option<bool>,
            Option<moon_core::market::CandleViewCfg>,
            Option<moon_core::config::ChartGraphicsCfg>,
            Option<moon_core::config::ChartLabelsCfg>,
            (Option<u8>, Option<bool>, Option<u16>),
            Vec<_>,
        ) = {
            let specs = &backend.read(cx).chart_specs;
            let main_spec = specs.iter().find(|s| s.group == group && s.num == 0);
            let main_scale = main_spec.and_then(|s| s.scale);
            let main_layout = main_spec.map_or((None, None, None), |s| {
                (s.layout_mode, s.layout_height_fit, s.layout_height_scroll)
            });
            let main_orderbook = main_spec.and_then(|s| s.orderbook_enabled);
            let main_show_zone = main_spec.and_then(|s| s.show_zone);
            let main_auto_pin = main_spec.and_then(|s| s.auto_pin);
            let main_axis_pos = main_spec.and_then(|s| s.price_axis_pos);
            let main_time_axis = main_spec.and_then(|s| s.time_axis_visible);
            let main_line_labels = main_spec.and_then(|s| s.line_labels);
            let main_cursor_labels = main_spec.and_then(|s| s.cursor_labels);
            let main_candle_view = main_spec.and_then(|s| s.candle_view);
            let main_chart_graphics = main_spec.and_then(|s| s.chart_graphics);
            let main_chart_labels = main_spec.and_then(|s| s.chart_labels.clone());
            let main_grid = main_spec.map_or((None, None, None), |s| {
                (s.layout_columns, s.layout_columns_exact, s.layout_min_slot)
            });
            let pending = specs
                .iter()
                .filter(|s| s.group == group && s.num >= 1 && s.detached.is_some())
                .map(|s| (s.num, s.bucket(), s.detached.unwrap(), s.scale))
                .collect();
            (
                main_scale,
                main_layout,
                main_orderbook,
                main_show_zone,
                main_auto_pin,
                main_axis_pos,
                main_time_axis,
                main_line_labels,
                main_cursor_labels,
                main_candle_view,
                main_chart_graphics,
                main_chart_labels,
                main_grid,
                pending,
            )
        };
        // Main's detect switch and the cap that goes with it. Read apart from the tuple above only
        // to keep that tuple from growing again; restored BEFORE the first ingest, so a Main saved
        // at its cap does not spend one detect getting there.
        let (main_detects, main_cap) = {
            let specs = &backend.read(cx).chart_specs;
            let main_spec = specs.iter().find(|s| s.group == group && s.num == 0);
            (
                main_spec.and_then(|s| s.main_detects),
                main_spec.map_or((None, None), |s| (s.max_charts, s.max_charts_evict)),
            )
        };
        if main_detects.is_some() {
            main.update(cx, |p, pcx| p.set_main_detects(main_detects, pcx));
        }
        if main_cap.0.is_some() || main_cap.1.is_some() {
            main.update(cx, |p, pcx| p.set_max_charts(main_cap.0, main_cap.1, pcx));
        }
        if main_scale.is_some() {
            main.update(cx, |p, pcx| p.set_scale(main_scale, pcx));
        }
        if main_layout.0.is_some() || main_layout.1.is_some() || main_layout.2.is_some() {
            main.update(cx, |p, pcx| {
                p.set_layout(main_layout.0, main_layout.1, main_layout.2, pcx)
            });
        }
        if main_grid.0.is_some() || main_grid.1.is_some() || main_grid.2.is_some() {
            main.update(cx, |p, pcx| {
                p.set_layout_columns(main_grid.0, main_grid.1, main_grid.2, pcx)
            });
        }
        if main_orderbook.is_some() {
            main.update(cx, |p, pcx| p.set_orderbook_enabled(main_orderbook, pcx));
        }
        if main_candle_view.is_some() {
            main.update(cx, |p, pcx| p.set_candle_view(main_candle_view, pcx));
        }
        if main_chart_graphics.is_some() {
            main.update(cx, |p, pcx| p.set_chart_graphics(main_chart_graphics, pcx));
        }
        if main_chart_labels.is_some() {
            main.update(cx, |p, pcx| p.set_chart_labels(main_chart_labels, pcx));
        }
        if main_show_zone.is_some() {
            main.update(cx, |p, pcx| p.set_show_zone(main_show_zone, pcx));
        }
        if main_auto_pin.is_some() {
            main.update(cx, |p, pcx| p.set_auto_pin(main_auto_pin, pcx));
        }
        if main_axis_pos.is_some() {
            main.update(cx, |p, pcx| p.set_price_axis_pos(main_axis_pos, pcx));
        }
        if main_time_axis.is_some() {
            main.update(cx, |p, pcx| p.set_time_axis_visible(main_time_axis, pcx));
        }
        if main_line_labels.is_some() {
            main.update(cx, |p, pcx| p.set_line_labels(main_line_labels, pcx));
        }
        if main_cursor_labels.is_some() {
            main.update(cx, |p, pcx| p.set_cursor_labels(main_cursor_labels, pcx));
        }
        // Seed new charts with the group's persisted window X scale from Shift+middle-click sync.
        let group_x_ppm = backend
            .read(cx)
            .layout
            .chart_x_ppm_by_group
            .get(&group)
            .copied();
        if group_x_ppm.is_some() {
            main.update(cx, |s, c| s.set_x_ppm(group_x_ppm, false, c));
        }
        // Lite: the strip's right cluster follows the group's Lite choice and flashes a
        // control «Show» points at in this window. Repaints only when what the strip draws
        // changed, never on a header-only tick in the popup.
        cx.observe_global::<crate::chrome::lite::LiteBus>(|this, cx| {
            let (backend, window) = (this.backend.clone(), this.window_handle);
            crate::chrome::lite::LiteHost::on_bus(
                this,
                cx,
                &backend,
                |this| &this.group,
                window,
                &crate::chrome::lite::LiteControl::CHART_STRIP,
                |this| &mut this.lite,
            );
        })
        .detach();
        cx.observe(&main, |this, main, cx| {
            // Captions edited from a chart's own right-click menu, arriving from the panel through
            // the stack. Persisted HERE because this is the half that knows which tab spec they
            // belong to — see `panels::chart::volume_menu`.
            //
            // Only while MAIN is the tab on screen: `apply_labels` writes to whichever tab is
            // active, so an edit relayed while an AddToChart tab is shown would be written into
            // that tab's spec. It cannot be relayed later either — the edit belongs to the chart it
            // was made on — so it is taken and dropped rather than held.
            if let Some(cfg) = main.update(cx, |stack, _| stack.take_pending_labels())
                && matches!(this.active, Tab::Main)
            {
                this.apply_labels(cfg, cx);
            }
            // Main owns focus changes, while ChartTabs owns the visible anchor-aware group target.
            this.sync_main_chart_target(cx);
            // A selected Auto core may have arrived before Main had an active slot. Include the
            // new target identity in the retry key so that opening Main resumes the pending move.
            this.sync_auto_workspace_chart(cx);
            #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
            this.sync_debug_main_chart(cx);
        })
        .detach();
        cx.subscribe_in(&backend, window, |this, _, step: &TabStep, window, cx| {
            this.step_tab(step, window, cx);
        })
        .detach();
        cx.subscribe(
            &backend,
            |this, _, rested: &crate::panels::ChartRested, cx| {
                this.on_chart_rested(rested, cx);
            },
        )
        .detach();
        cx.observe(&backend, |this, backend, cx| {
            // Drain apply-to-all requests from detached windows before the signature early return.
            this.drain_apply_all(cx);
            // And the defaults a press in ANY window set, which this window's stacks must stop
            // shadowing with overrides of their own.
            this.drain_default_clears(cx);
            // Shift+middle-click in this window applies its scale to every stack and persists it.
            this.drain_x_sync(cx);
            // Main or the selected core can change through ordinary Backend requests. An unchanged
            // failed target stays parked here; only the catalog channel re-arms catalog lookup.
            this.sync_auto_workspace_chart(cx);
            // A core that changed market: a sequence compare, so it runs before the signature
            // early return rather than widening the signature.
            this.sync_market_switch_closes(cx);
            // Before the signature early return below: the drawing state is not part of the
            // signature, whose change re-runs everything that follows it.
            fig_tools::follow_fig_state(this, |this| &mut this.fig_seen, cx);
            let sig = chart_tabs_sig(backend.read(cx), &this.group);
            if sig == this.last_sig {
                return;
            }
            this.last_sig = sig;
            #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
            this.drain_debug_fill_main_chart(cx);
            this.handle_open_request(true, cx);
            this.handle_open_compare_request(cx);
            this.ingest(cx);
            this.drain_chart_repin(cx);
            this.sync_active_scale(cx);
            this.sync_super_zoom(cx);
            this.sync_switch_charts(cx);
            this.sync_close_all_charts(cx);
            this.sync_center_chart(cx);
            this.sync_close_active_chart(cx);
            this.sync_main_chart_target(cx);
            this.sync_seen_for_active(cx);
            this.persist_scales(cx);
            this.sync_inactive_chart_visibility(cx);
            this.last_sig = chart_tabs_sig(backend.read(cx), &this.group);
            cx.notify();
        })
        .detach();
        let workspace_revision = backend.read(cx).workspace_revision();
        cx.observe(&workspace_revision, |this, _revision, cx| {
            this.sync_auto_workspace_chart(cx);
        })
        .detach();
        let market_catalog_revision = backend.read(cx).market_catalog_revision();
        cx.observe(&market_catalog_revision, |this, _revision, cx| {
            // A failed rail retarget must wake when its target catalog becomes resolvable even if
            // no unrelated Backend or workspace state changes.
            this.auto_workspace_chart_state.catalog_changed();
            this.sync_auto_workspace_chart(cx);
        })
        .detach();
        let coin_input = cx.new(|cx| MoonInputState::new(window, cx));
        // Mirror market-input changes into `coin_query` and reopen the match list. Cyrillic input
        // indicates an accidentally active Russian keyboard layout because tickers are Latin-only;
        // convert it in place, and the resulting change event will deliver the Latin text.
        cx.subscribe_in(
            &coin_input,
            window,
            |this, input, ev: &MoonInputEvent, window, cx| {
                // Focusing the field opens the list without typing: an empty field then shows
                // recents and the day's movers, which is what makes it browsable rather than a
                // box you must already know the answer to fill in.
                if matches!(ev, MoonInputEvent::Focus) {
                    this.open_coin_popup(cx);
                    return;
                }
                // Enter opens the first match on the active core -- the fast path beside the
                // multi-select one. See `common::coin_enter_handler`.
                if matches!(ev, MoonInputEvent::PressEnter { .. }) {
                    common::coin_enter_handler(this, input.clone(), window, cx);
                    return;
                }
                if matches!(ev, MoonInputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    if let std::borrow::Cow::Owned(en) =
                        crate::controls::coin_search::normalize_layout(&value)
                    {
                        input.update(cx, |st, c| st.set_value(en, window, c));
                        return;
                    }
                    if this.coin_query != value {
                        // Typing is a SEARCH, whatever tab is open, so the strip follows the text
                        // back to All rather than highlighting a tab whose list is not on screen.
                        // Deleting the text does not move the strip again — it is already on All,
                        // and pressing a tab is how the reader asks for another list.
                        if !value.trim().is_empty() {
                            this.coin_tab = crate::controls::coin_search::CoinTab::default();
                        }
                        // Clearing the text does not close the list; it falls back to suggestions.
                        this.coin_query = value;
                        // This branch REOPENS a closed list without passing `open_coin_popup`, so
                        // it owes that funnel's reset: an Auto rail move closes the popup from
                        // `sync_auto_workspace_chart`, and the next keystroke would otherwise bring
                        // it back carrying the previous scope's expanded rows.
                        if !this.popup_shows(ChartPopup::Coin) {
                            this.coin_expanded.clear();
                            this.coin_tab = crate::controls::coin_search::CoinTab::default();
                        }
                        this.open_chart_popup(ChartPopup::Coin, cx);
                    }
                }
            },
        )
        .detach();
        let layout_fit_input = cx.new(|cx| MoonInputState::new(window, cx));
        let layout_scroll_input = cx.new(|cx| MoonInputState::new(window, cx));
        let layout_max_charts_input = cx.new(|cx| MoonInputState::new(window, cx));
        let layout_min_slot_input = cx.new(|cx| MoonInputState::new(window, cx));
        for input in [
            &layout_fit_input,
            &layout_scroll_input,
            &layout_max_charts_input,
            &layout_min_slot_input,
        ] {
            common::subscribe_layout_commit(input, cx);
        }
        let book_width_input = cx.new(|cx| MoonInputState::new(window, cx));
        graphics_popup::subscribe_book_width(&book_width_input, window, cx);
        // Commit the custom-tab name field from the layout popup on blur or Enter.
        let custom_name_input = cx.new(|cx| MoonInputState::new(window, cx));
        common::subscribe_rename_commit(&custom_name_input, cx);
        // A strip that has just been built holds no overrides worth clearing; starting at the
        // current revision keeps it from replaying a press that happened before it existed. Read
        // BEFORE the handle moves into the struct.
        let initial_defaults_rev = backend.read(cx).chart_defaults_rev;
        let mut this = Self {
            backend,
            group,
            epoch,
            theme,
            main,
            add: Vec::new(),
            custom: Vec::new(),
            custom_labels: HashMap::new(),
            next_custom_num: CUSTOM_NUM_BASE,
            coin_selected: Vec::new(),
            coin_expanded: std::collections::HashSet::new(),
            custom_gate_gen: HashMap::new(),
            detached: Vec::new(),
            active: Tab::Main,
            host_visible: true,
            book_insets: [0.; 2],
            seen: HashMap::new(),
            add_seq: HashMap::new(),
            last_sig: initial_sig,
            apply_press: apply_row::ApplyPress::default(),
            last_defaults_rev: initial_defaults_rev,
            auto_workspace_chart_state: AutoWorkspaceChartState::seeded(
                initial_auto_workspace_core,
                initial_main_target,
            ),
            last_scale_rev: initial_scale_rev,
            last_super_zoom_rev: initial_super_zoom_rev,
            last_switch_charts_rev: 0,
            last_close_all_charts_rev: 0,
            last_market_switch_seq: initial_market_switch_seq,
            last_center_chart_rev: initial_center_chart_rev,
            last_close_active_chart_rev: 0,
            last_x_sync_rev: initial_x_sync_rev,
            restore_pending,
            window_handle: window.window_handle(),
            focus: cx.focus_handle(),
            body_focus: cx.focus_handle(),
            popup: popup_slot::PopupSlot::default(),
            layout_fit_input,
            layout_scroll_input,
            layout_max_charts_input,
            layout_min_slot_input,
            book_width_input,
            custom_name_input,
            coin_input,
            coin_query: String::new(),
            coin_tab: crate::controls::coin_search::CoinTab::default(),
            lite: crate::chrome::lite::LiteHost::default(),
            fig_seen,
            strip_room: strip_fit::StripRoom::default(),
        };
        // Read from the window being built rather than looked up later: `group_windows` is filled
        // only after `open_window` returns, so the deferred restore below has no addressable group
        // window and would put every restored chart on the primary display.
        let owner_display = crate::window::windowing::window_display_id(window, cx);
        this.restore_detached(owner_display, cx);
        this.restore_custom_tabs(cx);
        this.restore_pending_preset_tabs(cx);
        let strip = cx.entity().downgrade();
        this.backend.update(cx, |b, _| {
            b.preset_charts.insert(this.group.clone(), strip);
        });
        // A request can predate this group window. Consume it after the observers and child stacks
        // exist, but leave startup window/tab presentation to Shell's seeded revision cursor.
        this.handle_open_request(false, cx);
        this.sync_active_scale(cx);
        this.initialize_main_chart_target(cx);
        this.sync_super_zoom(cx);
        this.persist_scales(cx);
        this
    }

    /// Retarget Main after a changed concrete Auto rail selection without opening another slot.
    ///
    /// The same scope transition prunes accumulated coin-dropdown selections and closes the popup
    /// when any selected market falls outside the new concrete core.
    ///
    /// The current Main instrument is preserved only when the target core can actually serve it:
    /// exact market name, then catalog match key plus quote, then match key alone. Construction
    /// seeds the applied core only when the actual restored Main belongs to that core. Focus-only
    /// revisions compare equal, while a later Main move away from the selected core becomes a new
    /// retarget attempt. Overview clears the marker but deliberately leaves Main untouched.
    /// Failed resolution remains pending and retries only when the target catalog or Main target
    /// identity changes.
    ///
    /// Args:
    ///     cx: ChartTabs context used to resolve markets and replace or focus Main.
    ///
    /// Returns:
    ///     Nothing; missing current or target markets leave the visible chart and tab unchanged.
    fn sync_auto_workspace_chart(&mut self, cx: &mut Context<Self>) {
        let next = auto_workspace_chart_core(self.backend.read(cx), &self.group);
        // Prune the dropdown's accumulated checkboxes against the current scope, ahead of every
        // early return below. Retargeting can legitimately decline to commit — an unchanged retry
        // identity, an empty Main, an unresolvable market — while the rail has still moved, and a
        // reset sequenced behind the commit would leave invisible foreign markets selected and
        // counted in the popup footer.
        if prune_coin_selection_to_scope(&mut self.coin_selected, next) {
            self.close_chart_popup(ChartPopup::Coin, cx);
        }
        let current_target = self.main.read(cx).active_target(cx);
        let Some(target_core) = self
            .auto_workspace_chart_state
            .candidate(next, current_target.clone())
        else {
            return;
        };
        let Some((current_core, current_market)) = current_target else {
            return;
        };
        let target_market = {
            let backend = self.backend.read(cx);
            let source = backend.session.market_source();
            let current_label = source.market_label(current_core, &current_market);
            let match_key = current_label.match_key();
            let mut market_names = Vec::new();
            for query in [&current_market, &current_label.coin, &match_key] {
                for market in source.search_markets(target_core, query, AUTO_MARKET_SEARCH_LIMIT) {
                    if !market_names.contains(&market) {
                        market_names.push(market);
                    }
                }
            }
            let names: Vec<&str> = market_names.iter().map(String::as_str).collect();
            let labels = source.market_labels(target_core, &names);
            let candidates: Vec<(String, MarketLabel)> =
                market_names.into_iter().zip(labels).collect();
            preferred_auto_workspace_market(&current_market, &current_label, &candidates)
        };
        let Some(target_market) = target_market else {
            return;
        };
        self.main.update(cx, |main, main_cx| {
            main.replace_or_focus(target_core, target_market, main_cx)
        });
        self.auto_workspace_chart_state.commit(target_core);
        self.active = Tab::Main;
        self.sync_inactive_chart_visibility(cx);
        self.sync_seen_for_active(cx);
        self.sync_active_scale(cx);
        self.sync_super_zoom(cx);
        self.sync_main_chart_target(cx);
        self.persist_scales(cx);
        cx.notify();
    }

    /// Drain this group's current atomic Main-open request and reveal its target chart.
    ///
    /// Args:
    ///     allow_window_activation: Whether an activating request may raise the native window;
    ///         construction passes `false` so an older pending request cannot steal startup focus.
    ///     cx: ChartTabs context used to update Main and optionally activate the group window.
    ///
    /// Returns:
    ///     Nothing; requests owned by another group or replaced during the read phase stay intact.
    fn handle_open_request(&mut self, allow_window_activation: bool, cx: &mut Context<Self>) {
        let pending = {
            let b = self.backend.read(cx);
            b.pending_open_main_request_for_group(self.group.as_str())
                .cloned()
        };
        let Some((pending_core, pending_market)) = pending else {
            return;
        };
        let req = self.backend.update(cx, |b, bcx| {
            b.take_open_main_request_if_matches(
                self.group.as_str(),
                &(pending_core, pending_market.clone()),
                bcx,
            )
        });
        if let Some((core, market, history, tf, activate)) = req {
            // Captured before `history` moves. A Report-scoped request is the coin click in the
            // Report table, which is the ONE non-activating gesture that hands the chart the
            // keyboard below; every other `activate: false` producer — detect, log, screener,
            // plain table navigation — keeps the documented no-focus-change contract.
            let from_report = matches!(history, crate::backend::ChartHistoryScope::Report { .. });
            self.main
                .update(cx, |p, pcx| p.open_or_focus(core, market, history, pcx));
            self.active = Tab::Main;
            if let Some(tf) = tf {
                self.show_candles_of(tf, cx);
            }
            self.last_sig = chart_tabs_sig(self.backend.read(cx), self.group.as_str());
            // Raise and focus Main for a live activating request from a chart double-click or
            // Alerts coin click; construction still consumes the request without stealing focus.
            if activate && allow_window_activation {
                let handle = self.window_handle;
                cx.defer(move |app| {
                    let _ = handle.update(app, |_, window, _| window.activate_window());
                });
            } else if allow_window_activation
                && from_report
                && let Some(focus) = self.main.read(cx).active_focus_handle(cx)
            {
                // The Report coin click must still hand the chart the keyboard. Escape is a
                // window-root hotkey, so it reaches nothing while focus stays in the table that
                // opened the chart — the user had to click the plot before the key did anything.
                //
                // THREE gates, each closing a different way this could misbehave:
                // `allow_window_activation` excludes CONSTRUCTION, where taking focus would fight
                // the seeded startup presentation this call site exists to leave alone;
                // `from_report` keeps every other non-activating producer on the documented
                // no-focus-change contract, so navigating from a detect, the log or the screener
                // still cannot pull focus out of a text input the user is typing in; and
                // `is_window_active` means focus can never be pulled OUT of another window — it
                // only settles where focus lands inside the window the user is already in.
                let handle = self.window_handle;
                cx.defer(move |app| {
                    let _ = handle.update(app, |_, window, app| {
                        if window.is_window_active() {
                            window.focus(&focus, app);
                        }
                    });
                });
            }
            self.sync_inactive_chart_visibility(cx);
            self.sync_seen_for_active(cx);
            self.sync_active_scale(cx);
            self.sync_super_zoom(cx);
            self.sync_main_chart_target(cx);
            self.persist_scales(cx);
            let group = self.group.clone();
            self.backend.update(cx, |backend, backend_cx| {
                backend.request_chart_tabs_after_main_open(&group);
                backend_cx.notify();
            });
        }
    }

    /// Drain a detect context-menu request to open a new custom tab in comparison mode.
    /// The Backend atomically revalidates the captured producer authority before consumption.
    fn handle_open_compare_request(&mut self, cx: &mut Context<Self>) {
        let req = self.backend.update(cx, |b, _| {
            b.take_open_compare_request_for_group(self.group.as_str())
        });
        if let Some(((core, market), with)) = req {
            match with {
                // A comparison BETWEEN two charts: the one it was started from and the one asked
                // for. Anything else — a detect card, a coin menu, a Screener row — names one coin
                // and lets the tab gather the rest.
                CompareWith::Chart(anchor) => self.open_compare_with(anchor, (core, market), cx),
                CompareWith::EveryExchange => self.open_compare_tab(core, market, cx),
                CompareWith::Exchanges(exchanges, tf) => {
                    self.open_on_exchanges(core, market, &exchanges, tf, cx)
                }
            }
            self.last_sig = chart_tabs_sig(self.backend.read(cx), self.group.as_str());
        }
    }

    #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
    fn drain_debug_fill_main_chart(&mut self, cx: &mut Context<Self>) {
        let requested = self.backend.update(cx, |b, _| {
            if b.debug_fill_main_chart_group.as_deref() == Some(self.group.as_str()) {
                b.debug_fill_main_chart_group = None;
                Some(b.debug_fill_main_chart_rev)
            } else {
                None
            }
        });
        if requested.is_some() {
            let rev = requested.unwrap_or_default();
            let filled = self
                .main
                .update(cx, |panel, pcx| panel.debug_fill_history_to_capacity(pcx));
            if filled {
                log::info!(
                    "debug fill main chart: delivered group={} rev={} result=ok",
                    self.group,
                    rev
                );
            } else {
                log::warn!(
                    "debug fill main chart: delivered group={} rev={} result=failed",
                    self.group,
                    rev
                );
            }
            self.active = Tab::Main;
            self.last_sig = chart_tabs_sig(self.backend.read(cx), self.group.as_str());
            cx.notify();
        }
    }

    /// Return the active panel to display: Main or an AddToChart/Custom stack.
    fn active_element(&self) -> AnyElement {
        match &self.active {
            Tab::Main => self.main.clone().into_any_element(),
            Tab::Add(n, bucket) | Tab::Custom(n, bucket) => self
                .add_stack(*n, bucket)
                .map(|p| p.into_any_element())
                .unwrap_or_else(|| self.main.clone().into_any_element()),
        }
    }

    fn active_scale(&self, cx: &App) -> Option<f32> {
        match &self.active {
            Tab::Main => self.main.read(cx).scale(),
            Tab::Add(n, bucket) | Tab::Custom(n, bucket) => self
                .add_stack(*n, bucket)
                .map(|p| p.read(cx).scale())
                .unwrap_or_else(|| self.main.read(cx).scale()),
        }
    }

    /// Observe an ordinary AddToChart stack as a possible visible trading-target source.
    ///
    /// The observer is installed when either a live detect or startup restoration creates the
    /// stack. Detached stacks are harmless because `active_stack` excludes them; the same observer
    /// becomes effective if the panel is later repinned into the tab strip.
    ///
    /// Args:
    ///     stack: Ordinary AddToChart stack whose comparison anchor may change.
    ///     cx: Parent `ChartTabs` context used to retain the observer.
    ///
    /// Returns:
    ///     Nothing; notifications recompute the target only while this stack is active.
    pub(super) fn watch_regular_stack_target(
        &self,
        stack: &Entity<AddChartStack>,
        cx: &mut Context<Self>,
    ) {
        cx.observe(stack, |this, stack, cx| {
            let is_active = this
                .active_stack()
                .is_some_and(|active| active.entity_id() == stack.entity_id());
            // Only the ACTIVE tab's edit is taken, and only it is persisted here. A DETACHED
            // stack carries this observer too and is never active — its edits belong to the
            // window's own host, which relays them itself, so taking one here would swallow it.
            if is_active && let Some(cfg) = stack.update(cx, |stack, _| stack.take_pending_labels())
            {
                this.apply_labels(cfg, cx);
            }
            if is_active {
                this.sync_main_chart_target(cx);
            }
        })
        .detach();
    }

    /// Seed Backend with the restored target without replacing a durable header selection.
    ///
    /// Args:
    ///     cx: Parent context used to read the restored visible target and update Backend.
    ///
    /// Returns:
    ///     Nothing; this one-time construction path updates runtime target state only.
    fn initialize_main_chart_target(&self, cx: &mut Context<Self>) {
        let target = self.screen_target(cx).market();
        self.backend.update(cx, |b, _| {
            b.initialize_main_chart_target(&self.group, target)
        });
        self.sync_chart_books(cx);
    }

    /// Publish a runtime target change after construction and update durable selection semantics.
    ///
    /// Args:
    ///     cx: Parent context used to resolve the visible target and update Backend.
    ///
    /// Returns:
    ///     Nothing; Backend decides whether the target core genuinely changed.
    fn sync_main_chart_target(&self, cx: &mut Context<Self>) {
        let keys = self.screen_target(cx);
        if self.leads_header(cx) {
            let target = keys.market();
            self.backend
                .update(cx, |b, _| b.set_main_chart_target(&self.group, target));
        } else {
            let books = self.books_coin(cx);
            let tab = crate::backend::TabCharts { keys, books };
            self.backend
                .update(cx, |b, _| b.set_tab_charts(&self.group, tab));
        }
        // Everything that moves the visible target can also change which books are on screen.
        self.sync_chart_books(cx);
    }

    /// Refresh the debug-only Main chart handle after Main itself changes.
    ///
    /// Args:
    ///     cx: Parent context used to read Main and update Backend diagnostics.
    ///
    /// Returns:
    ///     Nothing; absent debug data leaves the previous handle untouched.
    #[cfg(any(debug_assertions, moon_profile_debug, feature = "debug-tools"))]
    fn sync_debug_main_chart(&self, cx: &mut Context<Self>) {
        if let Some(handle) = self.main.read(cx).debug_data_handle(cx) {
            self.backend.update(cx, |b, _| {
                b.register_debug_main_chart(self.group.clone(), handle)
            });
        }
    }

    /// Apply a scale COMMAND — the dropdown pick or a Scale hotkey step — to the active tab.
    ///
    /// Forced rather than set: both callers are the user asking for this scale now, and a value
    /// equal to the stored one is not "nothing to do" — it is the one way out of the manual Y view a
    /// vertical drag leaves behind (`stack::force_panels_scale`). Restores use `set_scale`.
    fn set_active_scale(&self, pct: Option<f32>, cx: &mut Context<Self>) {
        match &self.active {
            Tab::Main => self.main.update(cx, |p, pcx| p.force_scale(pct, pcx)),
            Tab::Add(n, bucket) | Tab::Custom(n, bucket) => {
                if let Some(stack) = self.add_stack(*n, bucket) {
                    stack.update(cx, |p, pcx| p.force_scale(pct, pcx));
                }
            }
        }
    }

    /// Apply a tab-strip scale-dropdown selection only to this window's active tab.
    /// Save the active tab's scale without changing the global `price_scale_rev`.
    pub(crate) fn pick_active_scale(&mut self, pct: Option<f32>, cx: &mut Context<Self>) {
        self.set_active_scale(pct, cx);
        self.persist_scales(cx);
        cx.notify();
    }

    // Market-input matching lives in `custom.rs`; tab-label construction follows below.

    /// Return a tab label as number-group, number-group-core, or number-group-link.
    fn add_label(&self, n: u32, bucket: &ChartBucket, cx: &App) -> String {
        chart_pane_label(&self.backend, &self.group, n, bucket, cx)
    }

    /// Mark attached stacks that are absent from the current GPUI scene so they do not run CPU
    /// preparation from chart-data observation.
    ///
    /// A hidden Charts dock passes `false` to every attached Main, Add, and Custom stack. While
    /// the dock is showing, each attached stack follows the active inner tab, including the active
    /// Add stack. Detached windows are not in these lists and keep their own visibility.
    ///
    /// Args:
    ///     cx: Tab context used to update attached stacks.
    ///
    /// Returns:
    ///     Nothing; `detached` is not visited.
    fn sync_inactive_chart_visibility(&self, cx: &mut Context<Self>) {
        let active = self.active.clone();
        let host_visible = self.host_visible;
        self.main.update(cx, |panel, pcx| {
            panel.set_scene_visible(host_visible && matches!(active, Tab::Main), pcx);
        });
        for (n, c, panel) in &self.add {
            let visible = host_visible && Tab::Add(*n, c.clone()) == active;
            panel.update(cx, |panel, pcx| panel.set_scene_visible(visible, pcx));
        }
        for (n, c, panel) in &self.custom {
            let visible = host_visible && Tab::Custom(*n, c.clone()) == active;
            panel.update(cx, |panel, pcx| panel.set_scene_visible(visible, pcx));
        }
    }

    fn sync_seen_for_active(&mut self, cx: &App) {
        if let Tab::Add(n, c) = self.active.clone()
            && let Some((_, _, panel)) = self.add.iter().find(|(num, cc, _)| *num == n && *cc == c)
        {
            let cnt = panel.read(cx).pane_count(cx);
            self.seen.insert((n, c), cnt);
        }
    }

    /// Consume a time-axis hotkey once, only in its owning group's active tab.
    fn sync_super_zoom(&mut self, cx: &mut Context<Self>) {
        let (rev, zoom_in, ours) = {
            let b = self.backend.read(cx);
            (
                b.super_zoom_rev,
                b.super_zoom_in,
                b.super_zoom_group.as_deref() == Some(&self.group),
            )
        };
        if rev == self.last_super_zoom_rev {
            return;
        }
        self.last_super_zoom_rev = rev;
        if !ours {
            return;
        }
        match &self.active {
            Tab::Main => self.main.update(cx, |p, pcx| p.super_zoom(zoom_in, pcx)),
            Tab::Add(n, bucket) | Tab::Custom(n, bucket) => {
                if let Some(stack) = self.add_stack(*n, bucket) {
                    stack.update(cx, |p, pcx| p.super_zoom(zoom_in, pcx));
                }
            }
        }
    }

    fn sync_active_scale(&mut self, cx: &mut Context<Self>) {
        let (rev, want, ours) = {
            let b = self.backend.read(cx);
            (
                b.price_scale_rev,
                b.price_scale,
                b.price_scale_group.as_deref() == Some(&self.group),
            )
        };
        // Apply a scale command only on a larger revision addressed to this group. Advance the
        // observed revision even for another group's bump so it cannot catch up here later.
        if rev != self.last_scale_rev {
            self.last_scale_rev = rev;
            if ours {
                self.set_active_scale(want, cx);
                return;
            }
        }
        // Otherwise mirror the active tab's scale into the backend for the toolbar label.
        let cur = self.active_scale(cx);
        self.backend.update(cx, |b, _| {
            if b.price_scale != cur {
                b.price_scale = cur;
            }
        });
    }

    /// Advance the Main stack's active chart for a larger `switch_charts_rev` addressed to this group.
    /// Always advance the observed revision so another group's bump cannot apply later. AddToChart
    /// and custom tiled lists have no single active chart and are unaffected.
    fn sync_switch_charts(&mut self, cx: &mut Context<Self>) {
        let (rev, ours) = {
            let b = self.backend.read(cx);
            (
                b.switch_charts_rev,
                b.switch_charts_group.as_deref() == Some(&self.group),
            )
        };
        if rev == self.last_switch_charts_rev {
            return;
        }
        self.last_switch_charts_rev = rev;
        if ours {
            self.main.update(cx, |s, scx| s.cycle_active(scx));
        }
    }

    /// Close every chart this group holds on a core that changed market — Main, AddToChart,
    /// custom and detached stacks alike (MoonBot 7.73 N11 `MarketChanged`).
    ///
    /// The core's old markets are gone (a spot-currency switch turns BTCUSDT into BTCUSDC) and
    /// MoonBot asks clients to drop that selection; left open, a chart keeps requesting a market
    /// the core no longer serves and shows nothing. Each group follows the backend's switch log by
    /// its own sequence, so every window acts on every switch exactly once.
    fn sync_market_switch_closes(&mut self, cx: &mut Context<Self>) {
        let (cores, seq) = self
            .backend
            .read(cx)
            .market_switches_after(self.last_market_switch_seq);
        if seq == self.last_market_switch_seq {
            return;
        }
        self.last_market_switch_seq = seq;
        for core in cores {
            log::info!(
                "group {}: closing the charts of core {core} after its market changed",
                self.group
            );
            self.main.update(cx, |s, scx| {
                s.close_core(core, scx);
            });
            for (_, _, stack) in self
                .add
                .iter()
                .chain(self.custom.iter())
                .chain(self.detached.iter())
            {
                stack.update(cx, |s, scx| {
                    s.close_core(core, scx);
                });
            }
        }
    }

    /// Close this group's Main stack on a larger global `close_all_charts_rev`.
    /// The unaddressed revision reaches every `ChartTabs` simultaneously; AddToChart and named
    /// custom tabs remain open.
    fn sync_close_all_charts(&mut self, cx: &mut Context<Self>) {
        let rev = self.backend.read(cx).close_all_charts_rev;
        if rev == self.last_close_all_charts_rev {
            return;
        }
        self.last_close_all_charts_rev = rev;
        self.main.update(cx, |s, scx| {
            s.close_all(scx);
        });
    }

    /// Moonbot's "Center chart" on a larger global `center_chart_rev`: EVERY chart this group holds
    /// — Main, AddToChart, custom and detached stacks alike — as Moonbot's Ctrl+Right does, and as
    /// the toolbar's Live flag already behaves. Unaddressed for the same reason `close_all_charts_rev`
    /// is: the press means the whole application, not the window it landed in.
    fn sync_center_chart(&mut self, cx: &mut Context<Self>) {
        let rev = self.backend.read(cx).center_chart_rev;
        if rev == self.last_center_chart_rev {
            return;
        }
        self.last_center_chart_rev = rev;
        self.main.update(cx, |s, scx| s.center_on_price(scx));
        for (_, _, stack) in self
            .add
            .iter()
            .chain(self.custom.iter())
            .chain(self.detached.iter())
        {
            stack.update(cx, |s, scx| s.center_on_price(scx));
        }
    }

    /// Close Main's active chart on a larger `close_active_chart_rev` for this group.
    /// This works in fullscreen and tiled-stack presentation and does not alter drawing mode. While
    /// another tab is shown, or another panel covers the charts, it closes nothing: Main's chart is
    /// not on screen then. When Escape empties an Auto Main stack, publish an ordered request for
    /// Shell to reveal Report.
    ///
    /// Args:
    ///     cx: Tab context used to read the addressed revision and update Main.
    ///
    /// Returns:
    ///     Nothing; unrelated or already-observed revisions are ignored.
    fn sync_close_active_chart(&mut self, cx: &mut Context<Self>) {
        let (rev, ours) = {
            let b = self.backend.read(cx);
            (
                b.close_active_chart_rev,
                b.close_active_chart_group.as_deref() == Some(&self.group),
            )
        };
        if rev == self.last_close_active_chart_rev {
            return;
        }
        self.last_close_active_chart_rev = rev;
        if ours {
            let main_surface_active = self.host_visible && matches!(self.active, Tab::Main);
            let closed = main_surface_active && self.main.update(cx, |s, scx| s.close_active(scx));
            let group = self.group.clone();
            self.backend.update(cx, |backend, backend_cx| {
                if backend.request_report_after_main_close(&group, closed, main_surface_active) {
                    backend_cx.notify();
                }
            });
        }
    }
}

impl ChartTabs {
    /// Only the active attached stack can share window coordinates with a docked book.
    ///
    /// On a tab of several charts the book follows the pointer, and room made for its rows would
    /// move the charts under that pointer, so the book keeps rows of its own there.
    pub(crate) fn book_axis(
        &self,
        core: CoreId,
        market: &str,
        cx: &App,
    ) -> Option<(Bounds<Pixels>, f32, moon_chart::price_level::PriceRows)> {
        if !self.host_visible {
            return None;
        }
        if let Some(stack) = self.active_stack() {
            let stack = stack.read(cx);
            if screen_target::stack_target(stack, cx) == crate::hotkeys::WindowTarget::SeveralCharts
            {
                return None;
            }
            return stack
                .chart_panels()
                .find_map(|panel| panel.read(cx).book_axis(core, market));
        }
        self.main
            .read(cx)
            .active_panel()?
            .read(cx)
            .book_axis(core, market)
    }

    /// Reconcile the measured delta against the previous reservation, including resizes.
    pub(crate) fn align_book(&mut self, gaps: Option<[f32; 2]>, cx: &mut Context<Self>) {
        let next = gaps.map_or([0.; 2], |gaps| {
            std::array::from_fn(|i| (self.book_insets[i] + gaps[i]).max(0.).round())
        });
        if self.book_insets != next {
            self.book_insets = next;
            cx.notify();
        }
    }
}

impl EventEmitter<PanelEvent> for ChartTabs {}
impl Focusable for ChartTabs {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Panel for ChartTabs {
    fn panel_name(&self) -> &'static str {
        "ChartTabs"
    }
    /// Visible tab caption. `panel_name` is the stable persistence key and stays untouched.
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        crate::persistence::panel_meta::tab_label(self.panel_name())
    }
    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::persistence::panel_meta::panel_title(self.panel_name())
    }
    fn dump(&self, _cx: &App) -> PanelState {
        // Do not persist AddToChart tabs; runtime detects recreate them.
        crate::persistence::dock_persist::panel_state_with_group("ChartTabs", &self.group)
    }
    fn background_policy(&self, _cx: &App) -> MoonBackgroundPolicy {
        MoonBackgroundPolicy::NoFill
    }

    /// Propagate dock-tab visibility into the attached chart stacks.
    ///
    /// `active` is whether this Charts panel is the front dock tab. An unchanged value returns
    /// without notifying, persisting, switching the inner tab, or touching detached windows.
    /// Keyboard focus is not consulted: a window can stay focused while this dock tab sits behind
    /// another.
    ///
    /// Args:
    ///     active: Whether the dock host is showing this panel.
    ///     _window: Unused. The dock passes the window that rendered the tab group.
    ///     cx: Panel context used to update attached stacks on a real change.
    ///
    /// Returns:
    ///     Nothing.
    fn set_active(&mut self, active: bool, _window: &mut Window, cx: &mut Context<Self>) {
        let _stall =
            crate::diag::stall::span(crate::diag::stall::StallKind::Activate, "chart-tabs")
                .with_window(|| _window.window_handle().window_id().as_u64());
        if self.host_visible == active {
            return;
        }
        self.host_visible = active;
        self.sync_inactive_chart_visibility(cx);
        self.sync_chart_books(cx);
    }
}

/// Build an AddToChart label for both the tab strip and detached-window title.
/// The base is number-group; per-core buckets append the core, named links append the link, and
/// shared buckets append nothing. An empty group falls back to the number alone.
fn chart_pane_label(
    backend: &Entity<Backend>,
    group: &str,
    n: u32,
    bucket: &ChartBucket,
    cx: &App,
) -> String {
    // A custom multi-market tab uses its `custom_label` or the localized default set label instead
    // of the raw 100000-series number; `custom_coins` in the spec identifies it.
    {
        let specs = &backend.read(cx).chart_specs;
        if let Some(s) = specs.iter().find(|s| s.matches(group, n, bucket))
            && s.custom_coins.is_some()
        {
            return s.custom_label.clone().unwrap_or_else(|| {
                t!("chart.tab.custom", n = n - CUSTOM_NUM_BASE + 1).to_string()
            });
        }
    }
    let mut label = if group.is_empty() {
        n.to_string()
    } else {
        format!("{n}-{group}")
    };
    let suffix = match bucket {
        ChartBucket::Shared => String::new(),
        ChartBucket::Core(cid) => backend
            .read(cx)
            .session
            .sessions()
            .iter()
            .find(|s| s.id == *cid)
            .map(|s| s.name.clone())
            .unwrap_or_default(),
        ChartBucket::Bundle(name) => name.clone(),
    };
    if !suffix.is_empty() {
        label.push('-');
        label.push_str(&suffix);
    }
    label
}
