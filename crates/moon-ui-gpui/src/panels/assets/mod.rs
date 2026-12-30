//! Assets panel/window. Top: core selector and dust threshold; then the positions/balances table
//! across every in-scope core (values and totals in USDT); then a footer carrying both summaries
//! — visible-row count and Σ on the left, the scope's account equity on the right.
//! Bottom (global window, detached Classic window, and Auto dock tab): the core list on the left
//! (free/total) and the selected core's wallet containers on the right (Spot/Futures/Quarterly,
//! named and shown per exchange — Bybit's are Unified Trading/Funding) — dragging a coin between
//! them opens a quantity dialog (defaulting to the whole free amount) and performs
//! the transfer. Classic dock tabs omit this section; Auto cannot detach, so the docked tab is
//! the window form.
//!
//! The same `AssetsView` lives in two shapes:
//! - as a dock panel inside a group window (`AssetsScope::Group`) — that group's cores. Classic
//!   dock tabs are table-only; Auto dock tabs show wallets because Auto cannot detach;
//! - as a global singleton window (`AssetsScope::All`, opened via the "⧉" button) — ALL
//!   connected cores. Window dedup lives in `Backend.assets_window` (like "Strategies").
//!
//! A futures core shows ONLY open positions in the table (the Moonbot rule, see
//! [`AssetsView::collect`]), so an account with no positions would look empty: the account
//! balance comes from the trust-aware balance surfaces ([`balances`]), not from a table row. A
//! synthetic per-market row would duplicate the margin onto every market, which is what that
//! rule exists to prevent.
//!
//! Split by responsibility: state/data/lifecycle/window here; the table, the core bar/list and
//! the footer in [`table`]; the selectable fields, their persistence and the header sort in
//! [`columns`]; balance aggregation and its trust-aware rendering in [`balances`];
//! the wallet containers and the drag&drop transfer dialog in [`wallets`].

pub(in crate::panels) mod balances;
mod cache;
mod collect;
mod columns;
mod dust;
mod idle;
mod render;
mod roster_width;
mod settings;
mod spot_order;
mod table;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod leak_fixture;
mod wallets;
mod window;

mod block;

use crate::panels::instance::BlockCx;
use crate::panels::instance::PanelSubscription as _;
use collect::{AssetEntry, WalletColumnSnapshot, money};
use columns::AssetCol;
use moon_core::config::presets::ids::BlockKind;
use wallets::{WalletCacheKey, core_brand};
pub use window::open;
use window::{ASSETS_HEADER_H, assets_header};

use std::collections::HashSet;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonBackgroundPolicy, MoonButton, MoonButtonSize, MoonButtonVariant, MoonDataCell, MoonDataRow,
    MoonDataTable, MoonDataTableColumn, MoonDataTableState, MoonDropdown, MoonInput,
    MoonInputState, MoonMenuItem, MoonPalette, MoonSlider, MoonSliderEvent, MoonSliderState,
    MoonTone, MoonWindowFrame, Panel, PanelEvent, PanelState, Root, h_flex, v_flex,
};

use crate::Backend;
use crate::design;
use crate::panels::RenderGate;
use crate::workspace::scope_marker::ScopeMarker;
use crate::workspace::{EffectiveCoreScope, RetainedCoreScope};
use moon_core::feed::{AssetRow, TransferAssetRow, WalletKind};
use moon_core::session::CoreId;
use moon_core::session::core_order::{CoreOrder, OrderedCores};
use moon_core::util::fmt;
use moon_core::venue::Brand;
use rust_i18n::t;

use balances::CoreAgg;
use moon_core::session::BalanceState;

/// Core scope represented by an Assets view.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum AssetsScope {
    /// Group-window dock panel containing that group's cores.
    Group(String),
    /// Global window containing all connected cores.
    All,
}

/// Choose the data scope and storage identity together, before the first balance query.
pub(super) struct AssetsBinding {
    scope: AssetsScope,
    block: BlockCx,
}

impl From<AssetsScope> for AssetsBinding {
    /// A live dock and the global window retain their original preference keys.
    fn from(scope: AssetsScope) -> Self {
        let block = match &scope {
            AssetsScope::Group(group) => BlockCx::first(BlockKind::Assets, group),
            AssetsScope::All => BlockCx::standalone(),
        };
        Self { scope, block }
    }
}

/// Assets dock panel or standalone window content.
pub struct AssetsView {
    block: crate::persistence::table_persist::TableBinding,
    /// Native FireTest form uses the ordinary Assets host, never a diagnostic window.
    #[cfg(debug_assertions)]
    pub(crate) firetest_f1: Option<Entity<crate::firetest::f1::Form>>,
    pub(super) backend: Entity<Backend>,
    scope: AssetsScope,
    /// Whether this view draws its own OS-window frame and persists its geometry. This is true for
    /// the global window; `DetachedWindow` frames detached views, and dock tabs need no frame.
    windowed: bool,
    /// Whether this host always shows the lower transfer area (global and detached windows).
    /// Auto dock tabs compute the same visibility from workspace mode so Classic tabs stay compact.
    show_wallets: bool,
    /// Auto Overview local wallet host. Independent of Classic [`Self::selected_core`] so a
    /// mode switch cannot leak a Classic click into Overview transfer.
    overview_wallet_pick: Option<CoreId>,
    /// Core selected for the lower wallet containers.
    pub(super) selected_core: Option<CoreId>,
    /// Hide asset rows worth less than this USDT threshold while retaining open positions whose
    /// notional reaches the market's minimum lot. A non-positive threshold shows every row of a
    /// spot core; a futures core lists its positions only, at every threshold.
    pub(super) min_value_usd: f64,
    /// Top-bar threshold slider state, ranging from 0 through 100 USD in steps of 1, defaulting to 1.
    min_value_slider: Entity<MoonSliderState>,
    /// Retained core filter for Classic group views and the global aggregate view; empty means all
    /// scoped cores. Group Auto pins its effective workspace scope without mutating this set.
    pub(super) sel_cores: HashSet<CoreId>,
    /// Whether the core list and wallet section is collapsed.
    pub(super) wallets_collapsed: bool,
    /// Whether that settings popup is showing. Process-lifetime state, never persisted.
    pub(super) wallet_settings_open: bool,
    /// UI-thread edge proving exchange logos were prewarmed off the render path.
    pub(super) exchange_logos_ready: bool,
    /// Changes only when the wallet host changes, including a round trip through another core.
    wallet_revision: u64,
    /// Last connection each core was asked to refresh for this open panel.
    wallet_requests: std::collections::HashMap<CoreId, (u64, u64)>,
    /// Redraw gate driven by the asset-related signature or a new one-second bucket, with a 250 ms
    /// minimum notification interval.
    gate: RenderGate,
    /// Inputs represented by the current caches: data revisions and the dust threshold.
    cache_sig: Option<(u64, u64)>,
    /// Catalogue-dependent rows need periodic retries until both market and label resolve.
    has_unresolved_market: bool,
    /// Order revisions represented by the cached sale markers.
    sale_sig: Option<u64>,
    /// Effective cores represented by the current rows and sale markers.
    cached_cores: Vec<(CoreId, String)>,
    /// Names of the cores in [`Self::cached_cores`] that reported Compact mode, for the note above
    /// the footer: such a core loads only its strategies' whitelisted markets, so a position or
    /// balance on any other coin of its account never reaches this table.
    cached_compact_cores: Vec<String>,
    cached_entries: Rc<Vec<AssetEntry>>,
    /// Open-order marks of the cached rows: the coins currently for sale and the open-order counts
    /// behind the row badge. Full rebuilds and order-only refreshes replace them; `sale_sig` tracks
    /// each cached core's `orders_table_rev`.
    order_marks: Rc<collect::OrderMarks>,
    /// Per-core balance figures and their trust classifications for the current scope.
    cached_aggs: Rc<Vec<CoreAgg>>,
    /// Content-measured preferred and minimum widths of the wallets roster,
    /// paired with the presentation it was measured under, or `None` while it needs re-measuring.
    ///
    /// Retained rather than measured per frame: the widest row is found by measuring every core
    /// name and figure, and `design::ui_text_width` resolves a font and walks every character on
    /// each call — a 200-core roster would pay that at repaint rate.
    ///
    /// TWO things invalidate it, and both are needed. `rebuild_cache` clears the slot when
    /// `cached_aggs`, the aggregates it is derived from, are replaced. The stored
    /// [`table::RosterWidthEnv`] covers the other half — a live language or scale change moves
    /// the correct width while touching no data revision at all, and on a quiet account the next
    /// data change may never come.
    cached_roster_auto_w: Option<(table::RosterWidths, table::RosterWidthEnv)>,
    /// Every in-scope core (after the filter) is a futures core. An empty table then means "no
    /// open positions" rather than "no assets": futures balances are quote-denominated and never
    /// reach the table. Computed in `rebuild_cache` to keep the store out of `render`.
    cached_all_futures: bool,
    /// Key of [`Self::cached_wallets`]: see [`Self::wallet_cache_key`].
    cached_wallet_key: Option<WalletCacheKey>,
    cached_wallets: Rc<Vec<WalletColumnSnapshot>>,
    /// Money the bots cannot trade with — in a wallet its account's cores do not trade from —
    /// keyed by the core row that carries the mark ([`idle`]). Rebuilt with the other caches; the
    /// signature covers every configured core, not only the scoped ones (`cache::idle_sig`),
    /// because an account is judged by all its cores.
    cached_idle: Rc<idle::IdleReport>,
    /// The footer's share of that money: its sum over the accounts the total counts, when the
    /// oldest list behind that sum arrived, and how many cores it still waits for. Rebuilt with
    /// `cached_idle`; the tooltip words it as it opens ([`Self::footer_tip`]).
    cached_idle_footer: idle::FooterIdle,
    /// Finite USDT value summed across the currently visible table rows.
    cached_total_value: f64,
    /// Visible rows whose value was not finite and so contributed nothing to `cached_total_value`.
    /// Counted rather than discarded: the row count includes them, so without this Σ would claim
    /// to cover rows it silently dropped — the same "partial sum shown as complete" the balance
    /// side of the footer is built to prevent.
    cached_value_excluded: usize,
    /// Scope marker for the balance summary, or `None` for the global window — deliberately
    /// outside workspace ownership, so it never hides a core. Rebuilt alongside `cached_aggs`.
    cached_scope_marker: Option<ScopeMarker>,
    /// Fields hidden by the column selector, persisted per context through
    /// [`crate::persistence::table_persist`]. Empty means every field is shown; the action buttons
    /// are a field like any other and can be hidden too.
    hidden_cols: Vec<AssetCol>,
    /// Active header sort as `(column, ascending)`. `None` keeps the default order — largest value
    /// first. Applied while rebuilding the cache, never during a repaint.
    sort: Option<(AssetCol, bool)>,
    /// Asset-table column widths and sorting state. Both persist through
    /// [`crate::persistence::table_persist`].
    table_state: Entity<MoonDataTableState>,
    /// Order this table last observed. The state observer also fires for a resize or a click,
    /// and the global window shares `assets-table:win` with a detached group window. Writing on
    /// those other notifications would replace the other window's drag.
    col_order_cache: Vec<SharedString>,
    /// Contextual width-storage ID: `assets-table:dock` for a dock tab and `assets-table:win` for
    /// standalone or detached views with wallets. Each mode retains independent widths.
    widths_id: String,
    /// Roster column's own width bag — NOT a `MoonDataTable`, just a single-entry width store
    /// reusing `MoonDataTableState` as a single-entry width store. Persists through
    /// [`crate::persistence::table_persist`] under [`Self::roster_widths_id`].
    roster_widths: Entity<MoonDataTableState>,
    /// Contextual width-storage ID for the roster bag: `assets-roster:dock` for a dock tab,
    /// `assets-roster:win` for standalone or detached views with wallets. The discriminator is
    /// the CONSTRUCTOR's `show_wallets` argument, not the render-time [`Self::wallets_visible`]:
    /// `restored_group` always passes `false`, so an Auto dock tab — which `wallets_visible`
    /// makes show the section anyway — keeps its own `:dock` roster width rather than sharing the
    /// detached/global `:win` one. Same behaviour [`Self::widths_id`] already has.
    roster_widths_id: String,
    /// Live roster-column divider drag, or `None` between drags.
    roster_drag: Option<table::RosterDragAnchor>,
    focus: FocusHandle,
}

impl crate::controls::CoreComboHost for AssetsView {
    /// Group Auto owns the effective scope and leaves the retained selection untouched.
    fn core_selection_pinned(&self, cx: &App) -> bool {
        self.effective_scope(self.backend.read(cx))
            .is_some_and(|scope| scope.is_workspace_owned())
    }

    /// Return the retained Classic or global core filter for shared picker edits.
    fn core_selection_mut(&mut self) -> &mut HashSet<CoreId> {
        &mut self.sel_cores
    }

    /// Rebuild the cached rows against the new filter and repaint.
    fn after_core_selection_change(&mut self, cx: &mut Context<Self>) {
        self.block
            .save_selection(&self.backend, &mut self.sel_cores, cx);
        let backend = self.backend.clone();
        self.rebuild_cache(backend.read(cx));
        cx.notify();
    }
}

impl AssetsView {
    /// Borrow the Classic picker without broadcasting or changing its selection.
    pub(crate) fn editor_selection(&self) -> &std::collections::HashSet<u64> {
        &self.sel_cores
    }

    /// Bind the draft before building the first balance cache, which can otherwise request transfers.
    pub(crate) fn preview(
        backend: Entity<Backend>,
        block: BlockCx,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let binding = AssetsBinding {
            scope: AssetsScope::Group(block.group.clone()),
            block,
        };
        Self::new(backend, binding, false, false, window, cx)
    }

    /// Build live and preview views through the same asynchronous logo and table setup.
    pub(super) fn new(
        backend: Entity<Backend>,
        binding: impl Into<AssetsBinding>,
        windowed: bool,
        show_wallets: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let AssetsBinding { scope, block } = binding.into();
        crate::shell::editor::gate::on_begin(
            &block,
            &backend,
            window.window_handle(),
            cx,
            |this, _| {
                this.wallet_settings_open = false;
            },
        );
        // Refresh sale markers independently between full rebuilds and periodic transfer retries.
        cx.observe(&backend, |this, backend, cx| {
            let _stall = crate::diag::stall::span(crate::diag::stall::StallKind::Observe, "assets");
            let now = moon_chart::paint::now_unix_ms();
            let b = backend.read(cx);
            let sig = this.assets_sig(b);
            let key = this.cache_key(sig);
            let sale = cache::sale_sig(b, &this.cached_cores);
            let step = this.gate.step(cache::mix(sig, sale), now);
            if this.gate.defer_if_inactive() {
                return;
            }
            let gate_due = cache::market_rebuild_due(step, this.has_unresolved_market);
            let (refresh, cache_sig, sale_sig) =
                cache::assets_observe_step(this.cache_sig, key, this.sale_sig, sale, gate_due);
            this.cache_sig = cache_sig;
            this.sale_sig = sale_sig;
            match refresh {
                cache::AssetsRefresh::Full => {
                    this.rebuild_cache(b);
                }
                cache::AssetsRefresh::SaleOnly => {
                    this.order_marks = Rc::new(this.collect_order_marks(b));
                }
                cache::AssetsRefresh::None => {}
            }
            let repaint = cache::repaint_retries_transfers(refresh, step);
            if repaint {
                this.request_missing_transfers(b);
            }
            if refresh != cache::AssetsRefresh::None || repaint {
                cx.notify();
            }
        })
        .until_release(cx);
        let workspace_revision = backend.read(cx).workspace_revision();
        cx.observe(&workspace_revision, |this, _revision, cx| {
            let backend = this.backend.clone();
            this.rebuild_cache(backend.read(cx));
            cx.notify();
        })
        .until_release(cx);
        let core_filter_revision = backend.read(cx).core_filter_revision();
        cx.observe(&core_filter_revision, |this, _revision, cx| {
            this.adopt_broadcast_core_filter(cx)
        })
        .until_release(cx);

        // Only the global standalone window owns persisted geometry; a dock panel uses its group window.
        if windowed {
            cx.observe_window_bounds(window, |this, window, cx| {
                let geom = crate::window::windowing::window_geom_rect(window, cx);
                this.backend.update(cx, |b, _| {
                    let geom = geom.keeping_display_of(b.layout.assets_window);
                    if b.layout.assets_window != Some(geom) {
                        b.layout.assets_window = Some(geom);
                        b.layout_dirty = true;
                    }
                });
            })
            .detach();
        }

        // Standalone and detached views with wallet containers use the `:win` width context; dock
        // tabs use `:dock`, retaining separate widths for each mode.
        let widths_id = block.table_id("assets-table", show_wallets);
        // The one-shot column migration runs before anything reads the saved sets: the column
        // order is seeded into the table state just below, and a migration after it would leave
        // the new column past the action buttons for this whole session.
        if !block.is_preview() {
            columns::migrate_ctx_columns(&backend, &widths_id, cx);
        }
        let saved_widths = crate::persistence::table_persist::saved(backend.read(cx), &widths_id);
        let asset_keys: Vec<&str> = columns::AssetCol::ALL
            .iter()
            .map(|column| column.key())
            .collect();
        let saved_order = crate::persistence::table_persist::restored_order(
            backend.read(cx),
            &widths_id,
            &asset_keys,
        );
        let col_order_cache = saved_order.clone();
        let table_state = cx.new(|_| {
            let mut s = MoonDataTableState::new();
            s.column_widths = saved_widths;
            s.column_order = saved_order;
            s
        });
        // Column resizing and dragging mutate the state. Order is stored beside widths, under the
        // same context id; the roster width bag below is not a column order. The cache skips a
        // resize or a click so another open table on this id keeps the drag it just saved.
        crate::persistence::table_persist::TableBinding::observe_writes(&block, || {
            cx.observe(&table_state, |this, state, cx| {
                crate::persistence::table_persist::persist(
                    &this.backend,
                    &this.widths_id,
                    &state,
                    cx,
                );
                if this.block.save_order(
                    &this.backend,
                    Some(&this.sel_cores),
                    &state,
                    &mut this.col_order_cache,
                    cx,
                ) {
                    return;
                }
                crate::persistence::table_persist::persist_order(
                    &this.backend,
                    &this.widths_id,
                    &state,
                    &mut this.col_order_cache,
                    cx,
                );
            })
        });

        // Roster column's own width bag, mirroring `table_state` above but for the single-entry
        // roster geometry (`roster_width::WIDTH_KEY`) instead of a `MoonDataTable`'s columns.
        let roster_widths_id = block.table_id("assets-roster", show_wallets);
        let saved_roster =
            crate::persistence::table_persist::saved(backend.read(cx), &roster_widths_id);
        let roster_widths = cx.new(|_| {
            let mut s = MoonDataTableState::new();
            s.column_widths = saved_roster;
            s
        });
        crate::persistence::table_persist::TableBinding::observe_writes(&block, || {
            cx.observe(&roster_widths, |this, state, cx| {
                crate::persistence::table_persist::persist(
                    &this.backend,
                    &this.roster_widths_id,
                    &state,
                    cx,
                );
                // Mandatory: nothing else observes this bag -- `bottom()` reads it during THIS view's
                // render, so without the notify a drag or a reset paints on some unrelated repaint.
                cx.notify();
            })
        });

        // Restore the shared "hide below N USD" threshold from `layout.toml`; default to 1 USD.
        let min_value_usd = backend
            .read(cx)
            .layout
            .assets_min_value
            .unwrap_or(1.0)
            .clamp(0.0, 100.0);
        // Top-bar threshold slider: 0 through 100, step 1, initialized from the persisted value.
        let min_value_slider = cx.new(|_| {
            MoonSliderState::new()
                .max(100.0)
                .min(0.0)
                .step(1.0)
                .default_value(min_value_usd as f32)
        });
        // A slider change immediately rebuilds the cached snapshot independently of the redraw
        // gate, persists the threshold, and requests a repaint.
        cx.subscribe(&min_value_slider, |this, _e, ev: &MoonSliderEvent, cx| {
            if let MoonSliderEvent::Change(v) = ev {
                let v = v.end() as f64;
                if this.min_value_usd != v {
                    this.min_value_usd = v;
                    let backend = this.backend.clone();
                    this.rebuild_cache(backend.read(cx));
                    this.persist_min_value(cx);
                    cx.notify();
                }
            }
        })
        .detach();

        cx.spawn(async move |view, cx| {
            cx.background_spawn(async { crate::media::exchange_logos::prewarm() })
                .await;
            cx.update(|cx| {
                let _ = view.update(cx, |this, cx| {
                    this.exchange_logos_ready = true;
                    cx.notify();
                });
            });
        })
        .detach();

        let mut this = Self {
            block: crate::persistence::table_persist::TableBinding::new(block, backend.read(cx)),
            #[cfg(debug_assertions)]
            firetest_f1: None,
            backend,
            scope,
            windowed,
            show_wallets,
            overview_wallet_pick: None,
            selected_core: None,
            min_value_usd,
            min_value_slider,
            sel_cores: HashSet::new(),
            wallets_collapsed: false,
            wallet_settings_open: false,
            exchange_logos_ready: false,
            wallet_revision: 0,
            wallet_requests: Default::default(),
            gate: RenderGate::default(),
            cache_sig: None,
            has_unresolved_market: false,
            sale_sig: None,
            cached_cores: Vec::new(),
            cached_compact_cores: Vec::new(),
            cached_entries: Rc::new(Vec::new()),
            order_marks: Rc::new(collect::OrderMarks::default()),
            cached_aggs: Rc::new(Vec::new()),
            cached_roster_auto_w: None,
            cached_all_futures: false,
            cached_wallet_key: None,
            cached_wallets: Rc::new(Vec::new()),
            cached_idle: Rc::new(idle::IdleReport::default()),
            cached_idle_footer: idle::FooterIdle::default(),
            cached_total_value: 0.0,
            cached_value_excluded: 0,
            cached_scope_marker: None,
            hidden_cols: Vec::new(),
            sort: None,
            table_state,
            col_order_cache,
            widths_id,
            roster_widths,
            roster_widths_id,
            roster_drag: None,
            focus: cx.focus_handle(),
        };
        // Request transfer assets from every scoped core. Spot wallets feed both the selected
        // core's lower containers and the upper table because some exchanges, including Bitget,
        // expose purchased coins only through `transfer_assets`, not per-market balances.
        let all_cores: Vec<CoreId> = this
            .scope_cores(this.backend.read(cx))
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        this.selected_core = all_cores.first().copied();
        // Restore the persisted field set before the first cache build so the initial frame already
        // renders the user's columns (already migrated above).
        if matches!(this.scope, AssetsScope::Group(_)) {
            this.observe_block(cx);
            if this.block.entry(this.backend.read(cx)).is_some() {
                this.set_block(this.block.clone(), cx);
                return this;
            }
        }
        this.apply_ctx_columns(cx);
        this.apply_ctx_sort(cx);
        // A group panel created while a filter is on air joins it, so a detached or restored tab is
        // not the one surface still showing every core.
        this.adopt_broadcast_core_filter(cx);
        let backend_for_initial_cache = this.backend.clone();
        this.rebuild_cache(backend_for_initial_cache.read(cx));
        this
    }

    /// Restores a group-scoped dock tab from `docks.json`.
    ///
    /// Classic keeps this table-only. Auto shows wallets at render time because it cannot detach.
    pub fn restored_group(
        backend: Entity<Backend>,
        group: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(backend, AssetsScope::Group(group), false, false, window, cx)
    }

    /// Builds group-scoped detached-window content with lower transfer containers.
    /// `DetachedWindow` supplies the frame and geometry persistence.
    pub fn detached_group(
        backend: Entity<Backend>,
        group: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(backend, AssetsScope::Group(group), false, true, window, cx)
    }

    /// Return connected scope cores in canonical order: one group or all groups.
    ///
    /// Reconcile retained selections against the full group, even while a preset hides them.
    /// The picker and incoming broadcasts use [`Self::displayed_scope_cores`] instead.
    pub(super) fn scope_cores(&self, b: &Backend) -> OrderedCores {
        CoreOrder::new(&b.config).from_sessions(b.session.sessions(), |s| match &self.scope {
            AssetsScope::Group(g) => &s.group == g,
            AssetsScope::All => true,
        })
    }

    /// Return scope cores the active preset actually displays — what the `core_bar` picker should
    /// offer, so it agrees with the table, wallets and totals it sits above.
    ///
    /// The global window (`AssetsScope::All`) passes `None`, and [`Backend::core_displayed`]
    /// answers `true` for every core under `None` — the same "never hides a core" behavior
    /// [`Self::scope_marker`] already documents for that window.
    pub(super) fn displayed_scope_cores(&self, b: &Backend) -> OrderedCores {
        let preset = match &self.scope {
            AssetsScope::Group(group) => {
                b.display_preset(crate::workspace::DisplayOwner::Group(group))
            }
            AssetsScope::All => None,
        };
        CoreOrder::new(&b.config).from_sessions(b.session.sessions(), |s| {
            (match &self.scope {
                AssetsScope::Group(g) => &s.group == g,
                AssetsScope::All => true,
            }) && b.core_displayed(preset, s.id)
        })
    }

    /// Resolve workspace ownership for a group view while leaving the global Assets window alone.
    ///
    /// Args:
    ///     b: Backend snapshot containing workspace authority and live group membership.
    ///
    /// Returns:
    ///     Effective group scope, or `None` for the deliberately aggregate global view.
    pub(super) fn effective_scope(&self, b: &Backend) -> Option<EffectiveCoreScope> {
        let AssetsScope::Group(_) = &self.scope else {
            return None;
        };
        let retained: Vec<CoreId> = self.sel_cores.iter().copied().collect();
        let retained = if retained.is_empty() {
            RetainedCoreScope::All
        } else {
            RetainedCoreScope::Explicit(&retained)
        };
        Some(self.block.scope(b, retained))
    }

    /// Build the balance summary's scope marker.
    ///
    /// Args:
    ///     b: Backend snapshot containing workspace authority and live group membership.
    ///
    /// Returns:
    ///     A marker built from the membership boundary's own counts, or `None` for the global
    ///     window — deliberately outside workspace ownership (frozen contract §11.2), so it never
    ///     hides a core and never lies about a scope it does not have.
    pub(super) fn scope_marker(&self, b: &Backend) -> Option<ScopeMarker> {
        let AssetsScope::Group(group) = &self.scope else {
            return None;
        };
        let scope = self.effective_scope(b)?;
        let preset = b.display_preset(crate::workspace::DisplayOwner::Group(group));
        Some(ScopeMarker::new(
            preset,
            scope.membership_shown(),
            scope.membership_total(),
        ))
    }

    /// Return the exact core/name pairs used by Assets queries and render caches.
    ///
    /// Args:
    ///     b: Backend snapshot containing configured cores and workspace authority.
    ///
    /// Returns:
    ///     Canonically ordered effective group pairs, or locally selected global core/name pairs.
    pub(super) fn query_cores(&self, b: &Backend) -> Vec<(CoreId, String)> {
        let all: Vec<(CoreId, String)> = self.scope_cores(b).into_iter().collect();
        let Some(scope) = self.effective_scope(b) else {
            return global_query_cores(all, &self.sel_cores);
        };
        all.into_iter()
            .filter(|(core, _)| scope.contains(*core))
            .collect()
    }

    /// Return the wallet-detail core visible under the workspace or standalone local scope.
    ///
    /// Auto Overview still needs a concrete transfer host so the window-form wallets stay usable.
    /// That host is the Overview list pick when it remains in scope, otherwise the first in-scope
    /// core. Classic retained `selected_core` is never consulted here: `resolve_workspace_wallet_core`
    /// keeps Overview as absence so a mode switch cannot leak a Classic click.
    ///
    /// Args:
    ///     b: Backend snapshot containing workspace authority.
    ///
    /// Returns:
    ///     Auto's selected core, Auto Overview's local host, the retained Classic core, or a
    ///     standalone host within the locally filtered query.
    pub(super) fn effective_wallet_core(&self, b: &Backend) -> Option<CoreId> {
        if matches!(self.scope, AssetsScope::All) {
            return global_wallet_core(&self.query_cores(b), self.selected_core);
        }
        let scope = self.effective_scope(b);
        let workspace_owned = scope
            .as_ref()
            .is_some_and(EffectiveCoreScope::is_workspace_owned);
        let workspace_core = scope.as_ref().and_then(|scope| match scope.label() {
            crate::workspace::EffectiveScopeLabel::Core(core) => Some(core),
            crate::workspace::EffectiveScopeLabel::All
            | crate::workspace::EffectiveScopeLabel::Selection(_)
            | crate::workspace::EffectiveScopeLabel::Overview => None,
        });
        if let Some(core) =
            resolve_workspace_wallet_core(workspace_owned, workspace_core, self.selected_core)
        {
            return Some(core);
        }
        if workspace_owned && let Some(scope) = scope.as_ref() {
            let ids = scope.ids();
            return self
                .overview_wallet_pick
                .filter(|core| ids.contains(core))
                .or_else(|| ids.first().copied());
        }
        None
    }

    /// Return whether this view should render the core list and transfer wallets.
    ///
    /// Global and detached hosts always show them. An Auto group dock tab shows them too, because
    /// Auto refuses detached windows; a Classic dock tab stays table-only.
    ///
    /// Args:
    ///     cx: Application context used to read the group's workspace mode.
    ///
    /// Returns:
    ///     `true` when the lower transfer section belongs on this host.
    pub(super) fn wallets_visible(&self, cx: &App) -> bool {
        if self.show_wallets {
            return true;
        }
        match &self.scope {
            AssetsScope::Group(group) => {
                self.backend.read(cx).workspace_mode(group)
                    == moon_core::config::WorkspaceMode::AutoTrading
            }
            AssetsScope::All => true,
        }
    }

    /// Toggles the multi-core filter. `None` represents All and clears the explicit selection back
    /// to the empty-means-all state. `Some(id)` toggles one core. The filter is not persisted and
    /// reopens as All. Group Auto owns the effective scope, so this method leaves the retained
    /// Classic selection unchanged.
    ///
    /// Args:
    ///     id: Core to toggle, or `None` for the All row.
    ///     cx: View context used to rebuild cached rows and request a repaint.
    ///
    /// Returns:
    ///     Nothing; Classic or global mode updates the filter, while group Auto is a no-op.
    pub(super) fn toggle_core(&mut self, id: Option<CoreId>, cx: &mut Context<Self>) {
        if self
            .effective_scope(self.backend.read(cx))
            .is_some_and(|scope| scope.is_workspace_owned())
        {
            return;
        }
        if !crate::controls::toggle_core_selection(&mut self.sel_cores, id) {
            return;
        }
        self.block
            .save_selection(&self.backend, &mut self.sel_cores, cx);
        let backend = self.backend.clone();
        self.rebuild_cache(backend.read(cx));
        cx.notify();
    }

    /// Toggle one exchange section in the retained Classic or global Assets filter.
    ///
    /// Empty means All before the click, so the first exchange selection becomes explicit. A
    /// fully selected exchange is removed without changing selections from other exchanges.
    /// Rendered ids that left the current group or global scope are ignored. Group Auto leaves the
    /// retained Classic selection unchanged.
    ///
    /// Args:
    ///     exchange_cores: Core ids captured from one rendered exchange section.
    ///     cx: View context used to rebuild cached rows and request a repaint.
    ///
    /// Returns:
    ///     Nothing; a retained-scope change rebuilds once, while stale-only and group Auto calls
    ///     are no-ops.
    pub(super) fn toggle_exchange_cores(
        &mut self,
        exchange_cores: Vec<CoreId>,
        cx: &mut Context<Self>,
    ) {
        if self
            .effective_scope(self.backend.read(cx))
            .is_some_and(|scope| scope.is_workspace_owned())
        {
            return;
        }
        let available = self
            .scope_cores(self.backend.read(cx))
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        if crate::controls::toggle_exchange_cores(&mut self.sel_cores, &available, exchange_cores) {
            self.block
                .save_selection(&self.backend, &mut self.sel_cores, cx);
            let backend = self.backend.clone();
            self.rebuild_cache(backend.read(cx));
            cx.notify();
        }
    }

    /// Persists the dust threshold to `layout.toml`. One value is shared by every Assets tab and
    /// window, so it has no scope key. Slider and wheel handlers call this method.
    pub(super) fn persist_min_value(&self, cx: &mut Context<Self>) {
        let v = self.min_value_usd;
        self.backend.update(cx, |b, _| {
            if b.layout.assets_min_value != Some(v) {
                b.layout.assets_min_value = Some(v);
                b.layout_dirty = true;
            }
        });
    }

    /// Handle a Core-cell click under global, Classic, or Auto authority.
    ///
    /// Global and Classic group views set the retained filter to the clicked core, or clear it when
    /// that core is already the sole selection. Group Auto ignores the shortcut because only the
    /// Shell rail owns selection.
    ///
    /// Args:
    ///     id: Core identity from the clicked asset row.
    ///     cx: View context used to update the owning authority and visible cache.
    ///
    /// Returns:
    ///     Nothing.
    pub(super) fn filter_to_core(&mut self, id: CoreId, cx: &mut Context<Self>) {
        if self
            .effective_scope(self.backend.read(cx))
            .is_some_and(|scope| scope.is_workspace_owned())
        {
            return;
        }
        self.sel_cores = crate::controls::next_core_filter(&self.sel_cores, &[id], false);
        self.block
            .save_selection(&self.backend, &mut self.sel_cores, cx);
        let backend = self.backend.clone();
        self.rebuild_cache(backend.read(cx));
        cx.notify();
    }

    /// Replace the retained filter with the one the Profit Monitor broadcast.
    ///
    /// Only a GROUP view adopts. The global Assets window is an application-wide aggregate by
    /// design — it has no workspace scope at all, which is the fact this reads — and the broadcast
    /// is a main-window gesture; narrowing that window from another one would take away the only
    /// surface that answers "everything I hold, everywhere".
    ///
    /// The intersection matters more here than anywhere else: `rebuild_cache` prunes the retained
    /// set against this scope on the very next line, and a set pruned empty means ALL cores — so a
    /// raw foreign id would WIDEN Assets while narrowing its neighbours.
    ///
    /// Args:
    ///     cx: View context used to rebuild cached rows and request a repaint.
    ///
    /// Returns:
    ///     Nothing; the global window, a broadcast about other groups, and an unchanged selection
    ///     all rebuild nothing.
    fn adopt_broadcast_core_filter(&mut self, cx: &mut Context<Self>) {
        if self.block.entry(self.backend.read(cx)).is_some() {
            return;
        }
        let broadcast = self.backend.read(cx).core_filter().clone();
        // Nothing published and nothing retained: leave before paying for the scope's core list.
        if broadcast.is_empty() && self.sel_cores.is_empty() {
            return;
        }
        // An absent scope IS the global window — the same authority that makes it an
        // application-wide aggregate everywhere else, rather than a second test for the same fact.
        // `is_workspace_owned` reads the group's mode, not the retained set, so one resolve before
        // the write answers both questions.
        let Some(scope) = self.effective_scope(self.backend.read(cx)) else {
            return;
        };
        let available: Vec<CoreId> = self
            .displayed_scope_cores(self.backend.read(cx))
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        if !crate::controls::apply_core_broadcast(&mut self.sel_cores, &broadcast, available) {
            return;
        }
        if scope.is_workspace_owned() {
            return;
        }
        let backend = self.backend.clone();
        self.rebuild_cache(backend.read(cx));
        cx.notify();
    }
}

/// Apply the standalone window's local selection without introducing workspace ownership.
///
/// Args:
///     cores: All connected cores in canonical display order.
///     selected: Local core selection; an empty set means All.
///
/// Returns:
///     Selected core/name pairs in their original order, shared by requests, rows and balances.
fn global_query_cores(
    cores: Vec<(CoreId, String)>,
    selected: &HashSet<CoreId>,
) -> Vec<(CoreId, String)> {
    cores
        .into_iter()
        .filter(|(core, _)| balances::in_scope(selected, *core))
        .collect()
}

/// Keep standalone wallet labels, cached balances and transfer authority on the same visible core.
///
/// Args:
///     cores: Locally filtered query cores in canonical order.
///     retained: Last wallet pick, preserved so clearing the filter can restore it.
///
/// Returns:
///     The retained core when visible, otherwise the first visible core, or no host for no cores.
fn global_wallet_core(cores: &[(CoreId, String)], retained: Option<CoreId>) -> Option<CoreId> {
    retained
        .filter(|core| cores.iter().any(|(id, _)| id == core))
        .or_else(|| cores.first().map(|(id, _)| *id))
}

/// Reconcile retained Classic Assets state only against the full configured/live scope.
///
/// Args:
///     valid: Full configured/live scope, never the narrower effective Auto query scope.
///     effective: Current query scope, supplied explicitly to prevent the two domains being
///         accidentally conflated during future cache refactors.
///     selected_filter: Retained Classic multi-core filter to prune for removed cores.
///     selected_wallet: Retained Classic wallet/detail core to repair with the first effective core
///         when removed.
///
/// Returns:
///     `true` when the retained wallet/detail core changed and its cache must be rebuilt.
fn reconcile_retained_assets_state(
    valid: &[CoreId],
    effective: &[CoreId],
    selected_filter: &mut HashSet<CoreId>,
    selected_wallet: &mut Option<CoreId>,
) -> bool {
    debug_assert!(effective.iter().all(|core| valid.contains(core)));
    // Auto's one-core `effective` slice is not evidence that any retained Classic selection was
    // removed from the configured/live universe.
    selected_filter.retain(|core| valid.contains(core));
    reconcile_wallet(valid, effective, selected_wallet)
}

/// Keep wallet details on a valid core independently of the portable filter.
fn reconcile_wallet(
    valid: &[CoreId],
    effective: &[CoreId],
    selected_wallet: &mut Option<CoreId>,
) -> bool {
    if selected_wallet.is_some_and(|core| valid.contains(&core)) {
        return false;
    }
    // Validity comes from the full scope, but fallback follows the cores actually listed. Choosing
    // a valid but filtered-out core here would silently replace the removed pick with a hidden one.
    let next = effective.first().copied();
    let changed = *selected_wallet != next;
    *selected_wallet = next;
    changed
}

/// Resolve Auto's temporary wallet target without overwriting the retained Classic detail core.
///
/// Args:
///     workspace_owned: Whether Auto currently owns the group panel's core selection.
///     workspace_core: Selected Auto core, or `None` for Auto Overview.
///     retained_core: User-selected Classic wallet/detail core.
///
/// Returns:
///     Auto's exact selected core or Overview absence; otherwise the retained Classic core.
fn resolve_workspace_wallet_core(
    workspace_owned: bool,
    workspace_core: Option<CoreId>,
    retained_core: Option<CoreId>,
) -> Option<CoreId> {
    if workspace_owned {
        workspace_core
    } else {
        retained_core
    }
}
