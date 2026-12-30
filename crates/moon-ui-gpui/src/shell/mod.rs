//! Shell for one group: one OS window containing a fixed header and trading toolbar, one
//! `DockArea`, and a fixed status bar.
//! Extracted from `main.rs`. `Backend` remains at the crate root, whose private fields are visible
//! to this descendant module.
//!
//! Responsibilities are split across submodules:
//! - [`init`] constructs `Shell`, builds the dock, and wires observers and subscriptions;
//! - [`actions`] drains inline-edit requests and engine-action toasts and handles window hotkeys;
//! - [`core_settings`] owns the core-settings popup state and commands;
//! - [`render`] composes each frame and the open trading-metric popup content;
//! - [`metrics`] owns toolbar trading-metric popups and commits TP/SL/leverage edits;
//! - [`docks`] detaches, restores, and repins ordinary panels and persists OS-window geometry;
//! - [`status_bar`] renders connection, license, and diagnostic status;
//! - [`quiet`] owns the header quiet-mode ("sleep") popup state and its editors, with
//!   [`quiet_popup`] rendering the content;
//! - [`lite`] owns the Lite "Controls display" popup state and «Show» (a click on a control's
//!   picture), with [`lite_popup`] rendering the content;
//! - [`ticker`] owns the header ticker-source picker.
//! - [`workspace`] owns independent mode layouts, the all-core rail, and chart reveal.

mod actions;
pub(crate) use actions::select_input_after_render;
mod core_settings;
// What the expert window shares with the gear popup: the per-core send both faces go through, the
// slider bounds their shared rows are drawn with, and the control store. Named items rather than
// the popup's whole module tree — `editors` comes across as a module because a second host
// implements its trait and calls its free functions, which is the one part of the popup's
// internals that is deliberately shared. `send_core_config` and the guard in front of it stay the
// popup's own: the expert window addresses cores picked in a list, not the group's active one.
pub(crate) use core_settings::draft::{
    ERRORS_LEVEL_BOUNDS, PING_LEVEL_BOUNDS, TAKE_PROFIT_BOUNDS, TRAILING_BOUNDS, VSTOP_BOUNDS,
    fmt_hhmm, parse_hhmm, parse_num, send_core_config_to,
};
pub(crate) use core_settings::editors;
pub(crate) use core_settings::{
    BlacklistReveal, CoinHighlight, CoreSettingsReveal, coin_blacklist_remove_button,
};
pub(crate) mod core_settings_popup;
pub(crate) mod docks;
pub(crate) mod editor;
mod fleet_model;
mod header;
mod init;
mod lite;
pub(crate) mod lite_popup;
mod metrics;
mod notices;
pub(crate) mod own_button;
pub(crate) mod presets;
mod quiet;
pub(crate) mod quiet_popup;
mod regions;
mod render;
pub(crate) use render::workspace_stack;
mod status_bar;
mod ticker;
mod workspace;

use std::rc::Rc;
use std::time::Instant;

use gpui::*;

use moon_core::config::WorkspaceMode;
use moon_ui::{DockArea, DockNamedLayout, MoonInputState, MoonSliderState, PanelView};

use crate::{Backend, controls};

/// Shell for one group and one OS window: fixed header and toolbar, one `DockArea`, and status bar.
///
/// The default dock places `ChartTabs` in the center-left, Detects in the right split, and Orders,
/// Assets, Report, Alerts, and Log in the lower tab strip. Those lower utility panels use the
/// ordinary dock-panel detach/repin subsystem; Detects and `ChartTabs` are excluded from it, while
/// `ChartTabs` manages detached chart windows through its own subsystem.
pub(crate) struct Shell {
    backend: Entity<Backend>,
    /// Process-wide updater observed separately from high-rate backend state.
    updater: Entity<crate::update::UpdateController>,
    group: String,
    dock: Entity<DockArea>,
    /// Retain the identity and panel state of slots a preset hides and of tabs the user removed.
    preset_hidden: Vec<Rc<dyn PanelView>>,
    /// Last published chart hosts. None forces the initial publication even for an empty dock.
    chart_hosts: Option<Vec<String>>,
    /// Multiple sync notifications may arrive before the first deferred apply.
    first_preset_scheduled: bool,
    /// Vertical overflow below the title bar at maximum content zoom.
    workspace_scroll: gpui::ScrollHandle,
    /// Last measured dock host, excluding the rail and chrome.
    dock_extent: Rc<std::cell::Cell<Size<Pixels>>>,
    /// MoonUI emits the final layout again when the drag ends.
    dock_dragging: Rc<std::cell::Cell<bool>>,
    /// Per-window editor projection and deferred changes during native drags.
    editor: workspace::EditorState,
    /// A draft replaces only the painted workspace. The live dock remains registered.
    editing: Option<Entity<editor::Editor>>,
    /// Full local Classic layout retained while Auto applies the shared name-only topology.
    classic_dock_layout: Option<DockNamedLayout>,
    /// Exact docked Classic panel identities suspended because Auto intentionally excludes them.
    classic_only_panels: Vec<Rc<dyn PanelView>>,
    /// Temporary local instances for panels whose Classic copies are suspended detached windows.
    auto_only_panels: Vec<Rc<dyn PanelView>>,
    /// Whether this Shell has joined the process-wide single-flight exchange-logo prewarm.
    exchange_logo_prewarm_started: bool,
    /// UI-thread edge proving the blocking logo prewarm completed before render-time resolution.
    exchange_logos_ready: bool,
    /// Memoized virtual-list model, validated against live inputs before reuse.
    rail_model: std::cell::RefCell<workspace::RailMemo>,
    /// Group connection and license model shared by stable frames.
    status_model: status_bar::StatusMemo,
    /// Window-local fit of the shared Auto topology.
    auto_fit: presets::DockFit,
    /// Suppress DockEvent persistence while either topology is installed programmatically.
    applying_auto_topology: bool,
    /// Monotonic token preventing an older deferred guard release from exposing newer effects.
    auto_topology_guard_generation: u64,
    /// Auto rail width fitted to this window from the global preference.
    rail_split: controls::held_split::HeldSplit,
    /// Workspace mode currently applied to `dock`, kept separate from persisted desired state.
    applied_workspace_mode: WorkspaceMode,
    /// Latest dock-layout reset generation this Shell has already served.
    served_dock_layout_reset: u64,
    /// Latest ordered Auto surface revision observed for this exact group.
    last_auto_surface_revision: u64,
    /// Coalesces backend and workspace-revision notifications into one window-aware dock update.
    workspace_sync_pending: bool,
    /// Previous-frame time and smoothed render FPS shown in the status bar, as in the egui host.
    last_frame: Option<Instant>,
    fps: f32,
    /// Backend-observer repaint throttle for telemetry such as book, CPU, and FPS values.
    ///
    /// Updating faster than roughly 4 Hz is not useful to a person and triggers a top-down render
    /// that includes the expensive Orders panel. User-driven toolbar changes bypass this throttle.
    last_notify: Option<Instant>,
    /// Last observed Follow state. User-driven Live/Pause changes bypass the 250 ms throttle so
    /// the toolbar button updates immediately.
    last_follow: bool,
    /// Last observed broad toolbar and order-controls revision.
    ///
    /// It advances for hotkey or direct size selection, size edits and wheel changes, fixed-sell
    /// slot changes, and fixed-sell percentage edits. Every such change bypasses the 250 ms
    /// throttle so the affected controls update immediately.
    last_order_size_rev: u64,
    /// Locale the dock header control tooltips were last resolved against.
    ///
    /// A language save reaches every open Shell only as a plain repaint (`cx.refresh_windows()`):
    /// MoonUI stores these strings once and clones them into controls on render, so unlike
    /// every other label here, nothing re-resolves them without this compare.
    dock_control_tooltips_locale: SharedString,
    /// Handle for this Shell's OS window, used by callbacks that lack `&mut Window`.
    /// Window-bound operations are deferred through this handle instead of moving into `render`.
    window_handle: AnyWindowHandle,
    /// Input for inline order-size editing after a toolbar button is double-clicked.
    /// One input per Shell is reused for every F button.
    size_input: Entity<MoonInputState>,
    /// The trading toolbar is this window's single size placement. Keep its
    /// visible address across region replay without persisting it in the layout.
    size_first: Rc<std::cell::Cell<usize>>,
    /// Toolbar order-size editor target as `(optional own core, F1-F6 index)`, or `None` when idle.
    size_edit: Option<(Option<moon_core::session::CoreId>, usize)>,
    /// Input for inline fixed-sell percentage editing after an S button is double-clicked, plus
    /// its `(write address, S1-S6 index, original text)` target.
    sell_input: Entity<MoonInputState>,
    sell_edit: Option<(crate::controls::MetricTarget, usize, String)>,
    /// Never-focused input state behind the Lite popup's picture of the chart strip's market
    /// search. The strip's own field belongs to `ChartTabs`, out of the Shell's reach, and an input
    /// drawn twice from one state would hand its caret bounds to whichever copy painted last.
    lite_search_preview: Entity<MoonInputState>,
    /// One-shot selection of the preset field after the frame mounting its editor is rendered.
    pending_preset_selection: Option<Entity<MoonInputState>>,
    /// Which manual-strategy quick-select slot has its assign menu open, as `(core, slot)`.
    ///
    /// Addressed by CORE rather than by group: the buttons belong to one core's slots, and the
    /// header's active core can change under an open menu — keeping the core in the key is what
    /// makes the menu close instead of silently retargeting.
    strat_slot_menu: Option<(moon_core::session::CoreId, usize)>,
    /// Whether the quick-select settings popup (per-slot visibility, the core's
    /// sell-price flag) is open, and the core it was opened FOR.
    ///
    /// The core is captured on open rather than resolved again on each write: `active_trade_core`
    /// can move on its own in the Auto workspace, and a caption typed for one core must not land in
    /// another's slots when the field finally blurs.
    strat_slots_open: bool,
    /// Width the header's last laid-out frame gave the manual-strategy cluster and the drag spacer
    /// beside it, in logical pixels; `None` until the header has been laid out once.
    ///
    /// The quick-select buttons fit themselves against THIS rather than against an estimate of the
    /// rest of the header: every other header section is rigid, so the layout engine already knows
    /// exactly what is left, and a hand-kept reservation went stale the first time a section was
    /// added without it (`terminal_chrome::strat_room_row`).
    header_strat_room: Option<f32>,
    /// Natural widths for testing a requested Lite reveal against the current header.
    header_needs: Option<crate::chrome::terminal_chrome::HeaderNeeds>,
    /// Sliders and fields for the TP/SL/leverage popups.
    ///
    /// They persist across renders. TP/SL seed and edit the group-local exit generation; leverage
    /// seeds and edits the active core plus Main-chart market. One set serves the window because
    /// only one metric popup can be open; TP uses separate fixed-range sliders for normal and
    /// `x_tmode` ranges.
    tp_slider_normal: Entity<MoonSliderState>,
    tp_slider_ext: Entity<MoonSliderState>,
    /// Fine TP slider for the sub-percent scalp path.
    ///
    /// Its fixed range is created up front, while opening the TP popup seeds the current value.
    tp_fine_slider: Entity<MoonSliderState>,
    sl_slider: Entity<MoonSliderState>,
    lev_slider: Entity<MoonSliderState>,
    tp_input: Entity<MoonInputState>,
    sl_input: Entity<MoonInputState>,
    lev_input: Entity<MoonInputState>,
    /// The open toolbar-metric popup and the address from which its slider and field were seeded.
    ///
    /// One field keeps TP, SL, and leverage mutually exclusive. The address travels with the open
    /// metric because handlers resolve their live target when an event fires, not when the popup
    /// opened; comparing both prevents a stale editor from continuing to write to an old core or
    /// market after the visible context moves.
    /// `None` means all three anchored popovers are closed.
    open_metric_popup: Option<controls::OpenMetricPopup>,
    /// Window-root focus handle that lets root `on_key_down` receive hotkeys even when Main is empty.
    /// It is focused at startup; chart or input clicks take focus, while F-key events bubble back.
    focus: FocusHandle,
    /// Reads Caps Lock and lone-modifier presses out of the modifier-change stream.
    ///
    /// Per window, because one press spans several events and two windows hold their own keyboards
    /// state as far as GPUI is concerned. See [`crate::hotkeys::resolve_modifiers`].
    modifier_watch: moon_ui::MoonHotkeyModifierWatch,
    /// Whether this OS window is active.
    ///
    /// Main inactivity tracking calls `Backend::note_main_input` only for an active window, so
    /// mouse movement over an inactive window cannot reset the timer. Set by the window-activation
    /// observer and also used to gate engine-action toasts.
    window_active: bool,
    /// Whether the active-core selector in the header is open.
    ///
    /// Shell owns this state so selecting a core can close the popover while clicks on exchange
    /// labels and the scroll area leave it open.
    header_core_selector_open: bool,
    /// Whether the workspace-mode picker in the header is open; Shell owns it like the core
    /// selector's so picking a mode can close the menu.
    header_workspace_mode_open: bool,
    /// Whether the header market badge's picker, currency or deployer (`chrome::market_badge`),
    /// is open.
    header_market_open: bool,
    /// Whether the controlled `MoonPopover` on the core-settings button is open.
    /// The popover handles outside-click dismissal, while opening seeds its editor fields.
    core_settings_open: bool,
    /// The core the core-settings editors were seeded from, and the only core they may write to.
    ///
    /// `None` while the popup is closed, and also while it is open over a core that had nothing to
    /// seed from — in which case every write is refused rather than aimed at whatever core is
    /// active. See `core_settings::resolve_core_settings_write`.
    core_settings_target: Option<core_settings::CoreSettingsTarget>,
    /// The popup's destructive action waiting for its confirming click — Cancel All Orders or
    /// Cancel Entries On Exchange. The first click arms it and the second sends it; one slot for
    /// both, so a click can only ever confirm the action that was armed.
    core_settings_armed: Option<core_settings::armed::ArmedAction>,
    /// Whether the core-settings coin blacklist uses its fixed-height multiline editor instead of
    /// the collapsed single-line field.
    core_settings_bl_expanded: bool,
    /// Coin revealed on the compact popup's blacklist. Survives a deferred seed.
    core_settings_bl_highlight: Option<core_settings::CoinHighlight>,
    /// Tab selected in the core-settings popup, retained across openings.
    core_settings_tab: core_settings_popup::CoreSettingsTab,
    /// The popup's Moon Streamer block, created the first time the General tab draws it.
    core_settings_streamer: Option<Entity<crate::controls::moon_streamer::MoonStreamerBlock>>,
    /// Staged settings both tabs edit, committed by OK and dropped by Cancel or a core switch.
    ///
    /// `None` also covers "the core's full configuration has not arrived yet", which is what the
    /// waiting placeholder renders against.
    core_settings_draft: Option<moon_core_settings::CoreConfig>,
    /// The draft as it was seeded, so an UNTOUCHED popup can follow the core instead of writing a
    /// stale page back over a change made elsewhere while it was open.
    core_settings_seed: Option<moon_core_settings::CoreConfig>,
    /// The popup's controls, built on first render of each row and dropped with the draft.
    ///
    /// The store and its re-seed rule are shared with the expert window; see
    /// [`core_settings::editors`].
    core_settings_editors: core_settings::editors::EditorStore,
    /// Whether the header quiet-mode ("sleep") settings popover is open.
    quiet_settings_open: bool,
    /// Whether the header's Lite "Controls display" popover is open.
    lite_settings_open: bool,
    picker: lite_popup::Picker,
    /// Whether this Shell already runs the repaint chain of a Lite flash — «Show» from the popup
    /// or the switch to Full (`chrome::lite::arm_reveal_repaint`), so a second reveal cannot stack
    /// a second chain.
    lite_reveal_armed: bool,
    /// Which popup-owning header and toolbar controls Lite's configuration hid last frame
    /// ([`crate::chrome::lite::LiteControl::bit`] each), so a popup closes on the edge where its
    /// trigger becomes hidden and not because a popup was opened with it hidden
    /// (`reconcile_lite_hidden_popups`). Starts with every bit set, so the first frame closes
    /// nothing.
    lite_hidden_popup_controls: u64,
    /// Whether the Auto rail's ⚙ run-control popup is showing.
    rail_settings_open: bool,
    /// `HH:MM` editor for the quiet-mode schedule start; seeded on open, committed on edit.
    quiet_from_input: Entity<MoonInputState>,
    /// `HH:MM` editor for the quiet-mode schedule end.
    quiet_to_input: Entity<MoonInputState>,
    /// `AddToChart` bypass-number editor (`3, 5`) for quiet mode.
    quiet_charts_input: Entity<MoonInputState>,
    /// Whether the header price-ticker source picker is open.
    ticker_popup_open: bool,
    /// Whether the pointer has entered the ticker popup, enabling dismissal when it later leaves.
    /// Set by the popup box's hover; the leave itself is read from the dismiss layer's hover,
    /// because the occluding result list un-hovers the box while the pointer is still inside.
    ticker_popup_hovered: bool,
    /// Coin search field used to build the ticker popup's market/core result list.
    ticker_input: Entity<MoonInputState>,
    /// Coin rows of the ticker popup whose core list the user has flipped open or shut.
    ///
    /// Holds what was TOGGLED away from the default, not what is open, so an opening popup needs no
    /// seeding; see `controls::coin_search::group_is_open`.
    ticker_expanded: std::collections::HashSet<crate::controls::coin_search::CoinGroupKey>,
    /// This window's clear colour, kept on the palette under the Facet skin, where the Auto rail,
    /// the chart tab strip and the gaps between chart tiles are unfilled and show it.
    ground: crate::design::FacetGround,
}

impl Shell {
    /// Read only the host and the already sampled frame rate for a problem report.
    pub(crate) fn report_host(&self) -> (Entity<Backend>, Option<u32>) {
        (
            self.backend.clone(),
            (self.fps.is_finite() && self.fps > 0.).then(|| self.fps.round() as u32),
        )
    }
}
