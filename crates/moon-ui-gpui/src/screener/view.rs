//! The Screener's coin table: its state, its refreshes and its drawing.
//!
//! [`ScreenerView`] owns filters, sorting, and cached-row rebuilds. Column definitions, value
//! sorting, and row rendering live in [`super::table`]; the window around the table, with its
//! title, tabs and settings, is [`super::window`].

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::*;
use moon_ui::{
    MoonButtonSize, MoonButtonVariant, MoonCheckbox, MoonDataTable, MoonDataTableState,
    MoonDropdown, MoonInput, MoonInputEvent, MoonInputState, MoonMenuItem, MoonPalette, MoonTheme,
    MoonVirtualListScrollHandle, h_flex, v_flex,
};
use rust_i18n::t;

use moon_core::market::listing::Listing;
use moon_core::session::CoreId;
use moon_core::venue::{CoreVenue, MarketKind};

use crate::controls::CoreComboHost;
use crate::display_text::plural_key;
use crate::panels::data_table_host;
use crate::tour::{self, ScreenerStop, TourTarget};
use crate::workspace::scope_marker::{self, ScopeMarker};
use crate::{Backend, design};

use super::prepared::{FilterMatches, SelectedRow};
use super::table::{
    COLS, ColDef, DEFAULT_MIN_VOL, DEFAULT_SORT, Entry, EntryVenue, RowStyle, UNKNOWN_CHOICE,
    column_title, migrate_layout, moon, moon_alpha, parse_vol, reset_layout_to_default,
    restore_visible_columns, screener_row, window_columns,
};
use super::volumes::{Home, Spread, VolumePopup, Volumes, VolumesChanged, exchange_of, floor_text};

mod alerted;
mod companion;
mod floor;
#[cfg(test)]
mod leak_fixture;
mod remember;

pub(in crate::screener) use floor::{MIN_COLUMN_W, bar_is_captioned, min_window_size};
pub(in crate::screener) use remember::{remembers, set_remembers};

/// `state` holding `text` with the cursor after it, as typing it would have left the box.
///
/// `default_value` leaves the cursor before the text, so a box restored by "Remember selection"
/// and reached from the keyboard would take the next keystroke in front of what it holds;
/// `set_value` puts the cursor at the end and emits no change event.
fn filled(
    mut state: MoonInputState,
    text: String,
    window: &mut Window,
    cx: &mut Context<MoonInputState>,
) -> MoonInputState {
    state.set_value(text, window, cx);
    state
}

/// What the Type list offers, in menu order. `None` is an exchange this build cannot name.
const TYPE_CHOICES: [Option<MarketKind>; 4] = [
    Some(MarketKind::Spot),
    Some(MarketKind::Futures),
    Some(MarketKind::Quarterly),
    None,
];

/// The Type list's choices with their captions, in menu order.
fn type_choices() -> [(Option<MarketKind>, String); 4] {
    TYPE_CHOICES.map(|kind| {
        let label = match kind {
            Some(kind) => t!(kind.label_key()).to_string(),
            None => UNKNOWN_CHOICE.to_string(),
        };
        (kind, label)
    })
}

/// The Listed list's choices with their captions, in menu order.
fn listed_choices() -> [(Listing, String); 4] {
    LISTED_CHOICES.map(|listing| {
        let label = match listing {
            Listing::Both => t!("screener.listed_both").to_string(),
            Listing::SpotOnly => t!("screener.listed_spot_only").to_string(),
            Listing::FuturesOnly => t!("screener.listed_futures_only").to_string(),
            Listing::Unknown | Listing::Pending => UNKNOWN_CHOICE.to_string(),
        };
        (listing, label)
    })
}

/// What the Listed list offers, in menu order: the answers first, unknown last.
const LISTED_CHOICES: [Listing; 4] = [
    Listing::Both,
    Listing::SpotOnly,
    Listing::FuturesOnly,
    Listing::Unknown,
];

/// Smallest window height accepted by the Screener's native host. The smallest width is worked out
/// from the control bar instead ([`min_window_size`]).
const MIN_WINDOW_HEIGHT: Pixels = px(480.0);

/// Design-unit horizontal inset of a tab's control row, on each side.
const BAR_PAD_X: f32 = 8.0;
/// Design-unit inset of that row over and under its controls.
const BAR_PAD_Y: f32 = 5.0;
/// Design-unit gap between two neighbouring controls of the row.
const BAR_GAP: f32 = 8.0;
/// Design-unit height a menu of the row leaves to what is over it, and to its distance from the window's
/// edge: a longer one would lie over the row, up to the window's own buttons.
const AROUND_MENU_H: f32 = 116.0;
/// Width of the Market box of the control bar, in pixels.
const FILTER_BOX_W: f32 = 90.0;

/// Owned counts reused across publications until the corresponding core receives new orders.
type OrderCounts = Arc<HashMap<String, u32>>;

/// Order totals signed by the core's table revision under the current fleet incarnation.
#[derive(Default)]
pub(crate) struct OrderCountMemo {
    fleet_epoch: u64,
    cores: HashMap<CoreId, (Option<u64>, OrderCounts)>,
}

impl OrderCountMemo {
    /// Retire counts when a removed core can reappear with a previously seen table revision.
    pub(crate) fn update_fleet_epoch(&mut self, epoch: u64) {
        if self.fleet_epoch != epoch {
            self.fleet_epoch = epoch;
            self.cores.clear();
        }
    }

    /// Return an owned snapshot for the publisher, scanning only a core with a new order batch.
    pub(crate) fn counts(
        &mut self,
        core: CoreId,
        table_revision: u64,
        orders: &[moon_core::feed::OrderRow],
    ) -> OrderCounts {
        let (revision, counts) = self.cores.entry(core).or_default();
        if *revision != Some(table_revision) {
            let mut next: HashMap<&str, u32> = HashMap::new();
            for order in orders {
                *next.entry(order.market.as_str()).or_default() += 1;
            }
            *counts = Arc::new(
                next.into_iter()
                    .map(|(market, count)| (market.to_owned(), count))
                    .collect(),
            );
            *revision = Some(table_revision);
        }
        Arc::clone(counts)
    }
}

impl crate::controls::CoreComboHost for ScreenerView {
    /// The Screener is a group-less singleton: no Auto workspace owns its selector.
    fn core_selection_pinned(&self, _cx: &App) -> bool {
        false
    }

    fn core_selection_mut(&mut self) -> &mut HashSet<u64> {
        &mut self.sel_cores
    }

    /// Apply the new selection and repaint.
    ///
    /// [`Self::rebuild`] does both halves this needs, as it does for the sort and the text boxes:
    /// it applies the controls to the rows already published at once, since those cover every
    /// core, and it starts a fresh publication with them rather than leaving the table on the old
    /// one until the trailing one-second refresh.
    fn after_core_selection_change(&mut self, cx: &mut Context<Self>) {
        self.rebuild(cx);
        self.remember(cx);
        cx.notify();
    }
}

/// State of the Screener's coin table, the window's Coin tab.
pub struct ScreenerView {
    pub(super) backend: Entity<Backend>,
    /// Cached rows after the current source, coin, volume, and sort selections are applied.
    rows: Rc<Vec<SelectedRow>>,
    /// Source rows and their dense counting identities are published together.
    prepared: std::sync::Arc<super::prepared::Prepared>,
    /// A newer refresh retires the previous publication task.
    prepare_task: Option<Task<()>>,
    /// Publication identity independent of user controls, which apply to either snapshot.
    prepare_seq: u64,
    /// Membership being prepared for the current publication and its cancellable UI handoff.
    scope_prime: Option<(Vec<Option<usize>>, Task<()>)>,
    /// Which filters had candidates in the last selection, before applying the volume limit.
    filter_matches: FilterMatches,
    order_counts: OrderCountMemo,
    /// Distinct markets before the coin and volume filters, the bar's "total".
    total: usize,
    /// Distinct markets among [`Self::rows`], the bar's "shown" — counted the same way.
    shown: usize,
    /// Distinct cores represented by the rows after filtering.
    cores_shown: usize,
    /// Whether the current selection folds a multi-core scope into one row per coin per exchange;
    /// false for a single core and for the per-core choice below.
    grouped_scope: bool,
    /// The saved choice to list a multi-core scope one row per core
    /// (`layout.screener_rows_per_core`), mirrored here so a re-select reads no layout.
    rows_per_core: bool,
    /// Workspace scope marker over every live session, or `None` when the preset is unresolved.
    /// A resolved full scope still keeps a marker whose facts are empty. Screener is a group-less
    /// singleton with no `EffectiveCoreScope` of its own, so this is built with
    /// `ScopeMarker::from_membership` instead of `Backend::new`.
    scope_marker: Option<ScopeMarker>,
    /// Live session count, the universe `scope_marker` was built over. Distinguishes "no session
    /// at all" (the original connect-a-core advice still applies) from "sessions exist but no
    /// rows survived filtering" (a different, non-actionable empty sentence).
    sessions_total: usize,
    /// Whether the current publication holds rows of at least one core the preset SHOWS.
    ///
    /// What tells "the control bar's controls left no row" from "nothing has arrived for what is
    /// on screen": rows of a core the preset hides are in the publication too, and counting them
    /// would blame the filters for a visible core that simply has no data yet.
    has_displayed_rows: bool,
    /// Whether cores are ticked in the selector and the table can show none of them now: they are
    /// switched off, hidden by the preset, or have not named their exchange yet while the Type list
    /// asks for one. The table says so instead of quietly showing the other cores.
    picked_cores_away: bool,
    /// Whether the table is empty because the Listed list hides rows whose answer is still on
    /// its way; see `Prepared::hides_waiting_rows`.
    listed_waiting: bool,
    /// Case-insensitive market or coin filter; a trailing space selects an exact ticker.
    coin_input: Entity<MoonInputState>,
    /// The table's own least volume as the trader typed it once, or as shipped: what it filters by
    /// until a number is edited in [`Self::volumes`]. Kept as text, so that "Remember selection"
    /// stores back what it read.
    dvol: String,
    /// The least volumes by exchange, shared with the Levels tab.
    volumes: Entity<VolumePopup>,
    /// What the least volumes of the cores shown came to when the rows were filtered last.
    floors: Spread,
    /// Sort key from `COLS` and descending/ascending direction.
    sort_key: String,
    sort_desc: bool,
    /// The cores ticked in the selector. Empty means every core.
    ///
    /// What the trader ticked, not what is there: a core that is away keeps its tick, and the rows
    /// are filtered by the ticked cores that are present ([`Self::filter_cached`]). This and the
    /// other controls of the bar below come back in the next window while "Remember selection" is
    /// on (`remember`).
    sel_cores: HashSet<CoreId>,
    /// The market kinds ticked in the Type list. Empty means every kind; `None`
    /// among them is an exchange this build cannot name.
    type_sel: HashSet<Option<MarketKind>>,
    /// The answers ticked in the Listed list. Empty means every answer.
    listed_sel: HashSet<Listing>,
    /// Whether the exchange logos have been rasterized off the render path; the Exchange column
    /// draws captions alone until then.
    exchange_logos_ready: bool,
    /// Visible `COLS` keys persisted in per-context table storage.
    ///
    /// Legacy `layout.screener_columns` is read only as a migration fallback.
    visible_cols: HashSet<String>,
    /// Retained table state for drag order, column widths, and the sort indicator.
    table_state: Entity<MoonDataTableState>,
    /// Order this table last observed. A resize or a header click notifies the same observer
    /// as a drag, and must not write an order that did not move.
    col_order_cache: Vec<SharedString>,
    /// One trailing refresh coalesces feed events without losing their final publication.
    refresh_task: Option<Task<()>>,
    /// Core and canonical market of the coin chosen in the table, painted with the table's
    /// selected-row tint on whichever line lists it now: the one the preview and the news show, or
    /// with both off the last one opened on a chart FROM this window (#1424). See [`companion`].
    ///
    /// The identity, not a line number: the list is rebuilt about once a second and its default
    /// order is volume, so the coin leaves the line it was clicked on. A chart opened anywhere else
    /// leaves it where it was.
    chosen: Option<(CoreId, String)>,
    /// The coins with a bell after their names.
    alerted: alerted::AlertedCoins,
    /// The preview beside the table and the news under it.
    companion: companion::Companion,
    /// Vertical scroll of the table's rows, held here so that the keys can move it (`super::keys`):
    /// the controlled table no longer handles them itself.
    rows_scroll: MoonVirtualListScrollHandle,
    /// Whether the table is on screen. While another tab of the window covers it, nothing the
    /// feed or the cores publish reaches it (`set_shown`).
    shown_on_screen: bool,
    focus: FocusHandle,
}

impl ScreenerView {
    /// Retain control state while the first market publication is prepared off-thread.
    pub(crate) fn new(
        backend: Entity<Backend>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The control bar as it was left, when "Remember selection" asks for it; the clean one otherwise.
        let bar = remember::opening(&backend.read(cx).layout);
        let coin_input = cx.new(|cx| {
            let state = MoonInputState::new(window, cx).placeholder(column_title("market"));
            filled(state, bar.coin, window, cx)
        });
        cx.subscribe(
            &coin_input,
            |this: &mut Self, _, ev: &MoonInputEvent, cx| {
                let _stall = crate::diag::stall::span(
                    crate::diag::stall::StallKind::Input,
                    "screener:input",
                );
                if matches!(ev, MoonInputEvent::Change) {
                    this.rebuild(cx);
                    this.remember(cx);
                    cx.notify();
                }
            },
        )
        .detach();
        let volumes = cx.new(|cx| {
            VolumePopup::new(
                backend.clone(),
                Home::Coins,
                parse_vol(bar.dvol.trim()),
                window,
                cx,
            )
        });
        // The rows are here already: other floors are another selection of them.
        cx.subscribe(&volumes, |this: &mut Self, _, _: &VolumesChanged, cx| {
            if this.shown_on_screen {
                this.filter_cached(cx);
                cx.notify();
            }
        })
        .detach();

        // Screener always runs in a separate window, so its width context is fixed to `:win`.
        let widths_id = crate::persistence::table_persist::ctx_id("screener-table", true);

        // Persist the new view and its migration marker together so later customizations survive.
        backend.update(cx, |b, _| {
            if migrate_layout(&mut b.layout, &widths_id) {
                b.layout_dirty = true;
            }
        });

        // Prefer the shared per-context `table_visible_columns` entry for `screener-table:win`.
        // When absent, migrate from legacy `screener_columns`. Ignore unknown keys left by renamed
        // or removed columns; an empty valid set falls back to the curated view.
        //
        // A layout saved before the PnL column was renamed keys it `session`, a key that is now
        // retired; the list, the sort and the widths all bring it current on read (see
        // `table::current_key`).
        let saved_cols = crate::persistence::table_persist::visible(backend.read(cx), &widths_id)
            .or_else(|| backend.read(cx).layout.screener_columns.clone())
            .map(super::table::migrate_legacy_keys);
        let visible_cols = restore_visible_columns(saved_cols);
        let restored_sort = super::table::restore_sort(
            super::table::migrate_legacy_sort(crate::persistence::table_persist::saved_sort(
                backend.read(cx),
                &widths_id,
            )),
            &visible_cols,
        );
        let saved_widths = super::table::migrate_legacy_widths(
            crate::persistence::table_persist::saved(backend.read(cx), &widths_id),
        );
        let screener_keys: Vec<&str> = COLS.iter().map(|column| column.0).collect();
        let saved_order = crate::persistence::table_persist::restored_order(
            backend.read(cx),
            &widths_id,
            &screener_keys,
        );
        let col_order_cache = saved_order.clone();
        let table_state = cx.new(|_| {
            let mut s = MoonDataTableState::new();
            s.set_sort(restored_sort.0.clone(), !restored_sort.1);
            s.column_widths = saved_widths;
            s.column_order = saved_order;
            s
        });
        // Column resizing and dragging mutate table state. Order uses its own helper so a panel
        // that already stores order elsewhere is not given a second copy. The cache skips a
        // notification that did not move the columns.
        let widths_id_obs = widths_id.clone();
        cx.observe(&table_state, move |this, state, cx| {
            crate::persistence::table_persist::persist(&this.backend, &widths_id_obs, &state, cx);
            crate::persistence::table_persist::persist_order(
                &this.backend,
                &widths_id_obs,
                &state,
                &mut this.col_order_cache,
                cx,
            );
        })
        .detach();

        // Both order/session changes and market-only updates affect the prepared rows.
        cx.observe(&backend, |this, _, cx| {
            this.request_refresh(cx);
            // The bell comes and goes with the alert, not with the next publication of the rows.
            if this.shown_on_screen && this.follow_alerts(cx) {
                cx.notify();
            }
        })
        .detach();
        let market_data_revision = backend.read(cx).market_data_revision();
        cx.observe(&market_data_revision, |this, _, cx| {
            this.request_refresh(cx);
        })
        .detach();
        let market_catalog_revision = backend.read(cx).market_catalog_revision();
        cx.observe(&market_catalog_revision, |this, _, cx| {
            this.request_refresh(cx);
        })
        .detach();

        // A membership-only save advances `workspace_revision` without notifying `Backend`, so the
        // gate above never fires for it; observe the revision directly to pick up the new preset.
        let workspace_revision = backend.read(cx).workspace_revision();
        cx.observe(&workspace_revision, |this, _revision, cx| {
            if this.shown_on_screen {
                this.rebuild(cx);
                cx.notify();
            }
        })
        .detach();

        // Rasterize the exchange logos off the render path, as every other logo-drawing surface
        // does; the Exchange column shows its captions alone until this lands.
        cx.spawn(async move |view, cx| {
            cx.background_spawn(async { crate::media::exchange_logos::prewarm() })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.exchange_logos_ready = true;
                this.companion.logos_ready(cx);
                this.volumes
                    .update(cx, |volumes, cx| volumes.logos_ready(cx));
                cx.notify();
            });
        })
        .detach();

        let rows_per_core = backend
            .read(cx)
            .layout
            .screener_rows_per_core
            .unwrap_or(false);
        let focus = cx.focus_handle();
        crate::shell::editor::gate::on_window_begin(
            &backend,
            window.window_handle(),
            cx,
            |this, cx| {
                this.companion.cancel_resize(cx);
            },
        );
        let mut this = Self {
            companion: companion::Companion::new(&backend, focus.clone(), cx),
            backend,
            rows: Rc::new(Vec::new()),
            cores_shown: 0,
            grouped_scope: false,
            rows_per_core,
            prepared: Default::default(),
            prepare_task: None,
            prepare_seq: 0,
            scope_prime: None,
            filter_matches: FilterMatches::default(),
            order_counts: OrderCountMemo::default(),
            total: 0,
            shown: 0,
            scope_marker: None,
            sessions_total: 0,
            has_displayed_rows: false,
            picked_cores_away: false,
            listed_waiting: false,
            coin_input,
            dvol: bar.dvol,
            volumes,
            floors: Spread::Same(0.0),
            sort_key: restored_sort.0,
            sort_desc: restored_sort.1,
            sel_cores: bar.sel_cores,
            type_sel: bar.type_sel,
            listed_sel: bar.listed_sel,
            exchange_logos_ready: false,
            visible_cols,
            table_state,
            col_order_cache,
            refresh_task: None,
            chosen: None,
            alerted: Default::default(),
            rows_scroll: MoonVirtualListScrollHandle::new(),
            shown_on_screen: true,
            focus,
        };
        this.rebuild(cx);
        this
    }

    /// Find the coins with an alert anew, if the figures changed.
    ///
    /// Returns:
    ///     Whether other coins have one now.
    fn follow_alerts(&mut self, cx: &App) -> bool {
        let b = self.backend.read(cx);
        let venues = b.session.core_venues();
        let figures = b.figures.borrow();
        self.alerted
            .follow(&figures, |core| venues.get(&core).map(|venue| venue.id))
    }

    /// Publish the latest snapshot within one second, even if no further events arrive; owe
    /// nothing while the table is hidden.
    fn request_refresh(&mut self, cx: &mut Context<Self>) {
        if !self.shown_on_screen || self.refresh_task.is_some() {
            return;
        }
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(1))
                .await;
            let _ = this.update(cx, |this, cx| this.rebuild(cx));
        }));
    }

    /// Expose admitted refreshes to the native event-routing regression probe.
    pub(crate) fn firetest_prepare_sequence(&self) -> u64 {
        self.prepare_seq
    }

    /// Prepare a coherent feed publication off-thread; the current controls remain immediate.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let _stall =
            crate::diag::stall::span(crate::diag::stall::StallKind::Input, "screener:rebuild");
        self.refresh_task = None;
        crate::diag::bump(&crate::diag::SCREENER_REBUILD);
        let visible = self.filter_cached(cx);
        let b = self.backend.read(cx);
        let source = b.session.market_source();
        let mut groups: Vec<(CoreId, Vec<CoreId>)> = Vec::new();
        let mut names = HashMap::new();
        let mut orders = HashMap::new();
        // Captions are resolved here, on the UI thread, where the session's venue map and the
        // translator are; the publication below runs in the background and only copies them.
        let mut venues: HashMap<CoreId, EntryVenue> = HashMap::new();
        let core_venues = b.session.core_venues();
        let store = b.session.store();
        self.order_counts
            .update_fleet_epoch(store.time_offset_epoch());
        for session in b.session.sessions() {
            names.insert(session.id, SharedString::from(session.name.clone()));
            if let Some(venue) = core_venues.get(&session.id) {
                venues.insert(session.id, entry_venue(venue));
            }
            if let Some(data) = store.core(session.id) {
                orders.insert(
                    session.id,
                    self.order_counts
                        .counts(session.id, data.orders_table_rev, &data.orders),
                );
            }
            let Some(provider) = source.provider_of(session.id) else {
                continue;
            };
            match groups.iter_mut().find(|(id, _)| *id == provider) {
                Some((_, members)) => members.push(session.id),
                None => groups.push((provider, vec![session.id])),
            }
        }
        self.prepare_seq = self.prepare_seq.wrapping_add(1);
        let seq = self.prepare_seq;
        let sort_key = self.sort_key.clone();
        let sort_desc = self.sort_desc;
        // The same answer the selection gives, so a per-core choice primes no grouped cache.
        let grouped = grouped_scope(&visible, self.rows_per_core);
        self.prepare_task = Some(cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_spawn(async move {
                    let mut entries = Vec::new();
                    for (provider, members) in groups {
                        let mut rows = source.screener_rows(provider, &members);
                        for row in &mut rows {
                            row.orders = orders
                                .get(&row.core)
                                .and_then(|counts| counts.get(row.market.as_str()))
                                .copied()
                                .unwrap_or(0);
                        }
                        entries.extend(entries_for(rows, &names));
                    }
                    for entry in &mut entries {
                        if let Some(venue) = venues.get(&entry.row.core) {
                            entry.venue = venue.clone();
                        }
                    }
                    let mut prepared =
                        super::prepared::Prepared::new(entries, &sort_key, sort_desc);
                    prepared.prime_partial_groups(&visible, grouped);
                    // Read after the rows were signed: the kept book is the one they were signed
                    // with, or a newer one, and either says when the waiting rows settle.
                    prepared.listing_settles_ms = source.listing_settles_ms();
                    std::sync::Arc::new(prepared)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.prepare_seq != seq {
                    return;
                }
                this.scope_prime = None;
                this.prepared = prepared;
                // The source snapshot is unfiltered: completion always applies the LATEST
                // source, scope, text, volume and sort, never the controls a job started with.
                this.filter_cached(cx);
                // An alert switched off or deleted from a chart's menu tells nobody.
                this.follow_alerts(cx);
                cx.notify();
            });
        }));
    }

    /// Filter published rows and return the visible core ranks for the next publication.
    fn filter_cached(&mut self, cx: &mut Context<Self>) -> HashMap<CoreId, Option<usize>> {
        let coin = CoinQuery::new(&self.coin_input.read(cx).value()).listed_in(&self.listed_sel);
        // An exchange that has just come gets its line in the popup.
        self.volumes.update(cx, |volumes, cx| volumes.refresh(cx));
        let b = self.backend.read(cx);
        let venues = b.session.core_venues();
        let volumes = Volumes::saved(&b.layout, parse_vol(self.dvol.trim()));
        let floors: Vec<f64> = self
            .prepared
            .cores
            .iter()
            .map(|core| volumes.floor(&exchange_of(venues.get(core))))
            .collect();
        let preset = b.display_preset(crate::workspace::DisplayOwner::Singleton);
        let sessions = b.session.sessions();
        self.sessions_total = sessions.len();
        let mut displayed: HashMap<_, _> = sessions
            .iter()
            .enumerate()
            .map(|(rank, session)| {
                (
                    session.id,
                    b.core_displayed(preset, session.id).then_some(rank),
                )
            })
            .collect();
        self.scope_marker = ScopeMarker::from_membership(
            preset,
            sessions
                .iter()
                .map(|session| displayed[&session.id].is_some()),
        );
        // Every core in the publication has rows, so one displayed core among them is enough.
        self.has_displayed_rows = self
            .prepared
            .cores
            .iter()
            .any(|core| displayed.get(core).copied().flatten().is_some());
        drop_other_kinds(&mut self.sel_cores, &self.type_sel, venues);
        displayed.retain(|&core, rank| rank.is_some() && self.source_admits(core, venues));
        self.picked_cores_away = !self.sel_cores.is_empty() && displayed.is_empty();
        let allowed = self.prepared.ranks_for(&displayed);
        self.floors = Spread::of(
            (floors.iter().zip(&allowed)).filter_map(|(floor, rank)| rank.map(|_| *floor)),
            volumes.common(),
        );
        let grouped = grouped_scope(&displayed, self.rows_per_core);
        self.grouped_scope = grouped;
        if self.prepared.needs_scope_prime(&allowed, grouped) {
            self.prime_scope(allowed, cx);
            return displayed;
        }
        self.scope_prime = None;
        let selection = self.prepared.select(
            &allowed,
            &coin,
            &floors,
            &self.sort_key,
            self.sort_desc,
            grouped,
        );
        self.listed_waiting = selection.rows.is_empty()
            && self
                .prepared
                .hides_waiting_rows(&allowed, &coin, &floors, grouped);
        self.rows = Rc::new(selection.rows);
        self.total = selection.total;
        self.shown = selection.shown;
        self.cores_shown = selection.cores_shown;
        self.filter_matches = selection.filters;
        self.follow_rows(cx);
        displayed
    }

    /// Rebuild the current publication's membership off the UI thread when the scope changes.
    /// Hide the previous scope's rows until the replacement is ready for navigation.
    fn prime_scope(&mut self, ranks: Vec<Option<usize>>, cx: &mut Context<Self>) {
        if self
            .scope_prime
            .as_ref()
            .is_some_and(|(pending, _)| *pending == ranks)
        {
            return;
        }
        self.rows = Rc::default();
        self.total = 0;
        self.shown = 0;
        self.cores_shown = 0;
        let prepared = Arc::clone(&self.prepared);
        let pending = ranks.clone();
        let job = cx.background_spawn(async move { prepared.prepare_partial_groups(ranks) });
        self.scope_prime = Some((
            pending,
            cx.spawn(async move |this, cx| {
                let scope = job.await;
                let _ = this.update(cx, |this, cx| {
                    this.prepared.install_partial_groups(scope);
                    this.filter_cached(cx);
                    cx.notify();
                });
            }),
        ));
    }

    /// Apply the header order immediately and refresh its source data for the next publication.
    fn set_sort(&mut self, key: &str, desc: bool, cx: &mut Context<Self>) {
        let next = super::table::restore_sort(
            Some(moon_core::config::TableSortPreference {
                column: key.to_string(),
                ascending: !desc,
            }),
            &self.visible_cols,
        );
        self.apply_sort(next, true, cx);
    }

    /// Apply `(key, descending)` as the table's order and rebuild; `store` writes it over the stored
    /// preference.
    fn apply_sort(&mut self, next: (String, bool), store: bool, cx: &mut Context<Self>) {
        self.sort_key = next.0;
        self.sort_desc = next.1;
        let indicator_key = self.sort_key.clone();
        let indicator_ascending = !self.sort_desc;
        self.table_state.update(cx, move |state, _| {
            state.set_sort(indicator_key, indicator_ascending)
        });
        if store {
            let preference =
                ((self.sort_key.as_str(), self.sort_desc) != DEFAULT_SORT).then(|| {
                    moon_core::config::TableSortPreference {
                        column: self.sort_key.clone(),
                        ascending: !self.sort_desc,
                    }
                });
            let id = crate::persistence::table_persist::ctx_id("screener-table", true);
            crate::persistence::table_persist::set_sort(&self.backend, &id, preference, cx);
        }
        self.rebuild(cx);
        cx.notify();
    }

    /// Toggle one core in the selector; `None` is the All row and clears it.
    fn toggle_core(&mut self, id: Option<CoreId>, cx: &mut Context<Self>) {
        if crate::controls::toggle_core_selection(&mut self.sel_cores, id) {
            self.after_core_selection_change(cx);
        }
    }

    /// Toggle every displayed core of one exchange section in the selector.
    ///
    /// Ids the menu was rendered with are checked against the cores the selector lists NOW, so a
    /// section captured before a preset or kind change cannot select a core the table no longer
    /// lists.
    fn toggle_exchange_cores(&mut self, exchange_cores: Vec<CoreId>, cx: &mut Context<Self>) {
        let available: HashSet<CoreId> = {
            let b = self.backend.read(cx);
            let preset = b.display_preset(crate::workspace::DisplayOwner::Singleton);
            let venues = b.session.core_venues();
            b.session
                .sessions()
                .iter()
                .map(|session| session.id)
                .filter(|&core| b.core_displayed(preset, core) && self.kind_lists(core, venues))
                .collect()
        };
        if crate::controls::toggle_exchange_cores(&mut self.sel_cores, &available, exchange_cores) {
            self.after_core_selection_change(cx);
        }
    }

    /// Whether the source selector and the Type list let `core`'s rows through; the display
    /// preset is a separate test.
    ///
    /// The one reading of both controls: the row filter and the row's coin menu, whose "N cores"
    /// targets cover the cores the table shows, both ask here so the two cannot drift apart. An
    /// empty selection is every core. The kind is the core's, not the market's — a core is
    /// connected to one market kind of one exchange — which is why the Type list is decided here,
    /// per core, rather than per row.
    ///
    /// Args:
    ///     core: The core whose rows are asked about.
    ///     venues: The session's venue map, for the core's market kind.
    pub(super) fn source_admits(&self, core: CoreId, venues: &HashMap<CoreId, CoreVenue>) -> bool {
        (self.sel_cores.is_empty() || self.sel_cores.contains(&core))
            && self.kind_lists(core, venues)
    }

    /// Whether the Type list keeps `core` in the table at all.
    ///
    /// Asked by the core selector too: a core the list has taken out of the table must not stay
    /// tickable there, or ticking it alone would empty the table with nothing on screen to say why.
    fn kind_lists(&self, core: CoreId, venues: &HashMap<CoreId, CoreVenue>) -> bool {
        type_admits(&self.type_sel, kind_of(venues.get(&core)))
    }

    /// Tick or untick one market kind in the Type list; `None` is the All row and clears it.
    ///
    /// Applied to the rows already published and nothing more: the list chooses among them and
    /// changes nothing a publication reads, so starting one — as the sort and the text boxes do,
    /// to resample the feed — would only re-read every core for the same rows.
    fn toggle_type(&mut self, choice: Option<Option<MarketKind>>, cx: &mut Context<Self>) {
        toggle_choice(&mut self.type_sel, choice, TYPE_CHOICES.len());
        self.filter_cached(cx);
        self.remember(cx);
        cx.notify();
    }

    /// Tick or untick one answer in the Listed list; `None` is the All row and clears it. Applied
    /// to the published rows, as the Type list is.
    fn toggle_listed(&mut self, choice: Option<Listing>, cx: &mut Context<Self>) {
        toggle_choice(&mut self.listed_sel, choice, LISTED_CHOICES.len());
        self.filter_cached(cx);
        self.remember(cx);
        cx.notify();
    }

    /// Toggle a column and persist the visible keys in canonical `COLS` order.
    ///
    /// The last visible column cannot be hidden because that would empty the table.
    fn toggle_col(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.visible_cols.contains(key) {
            if self.visible_cols.len() == 1 {
                return;
            }
            self.visible_cols.remove(key);
        } else {
            self.visible_cols.insert(key.to_string());
        }
        self.persist_visible_cols(cx);
        self.resort_if_sort_hidden(cx);
    }

    /// Move the sort off a column that is no longer visible, to the fallback [`Self::set_sort`] picks.
    fn resort_if_sort_hidden(&mut self, cx: &mut Context<Self>) {
        if !self.visible_cols.contains(&self.sort_key) {
            let (key, desc) = (self.sort_key.clone(), self.sort_desc);
            self.set_sort(&key, desc, cx);
        }
    }

    /// Toggle every column on, or retain only the first when all are already visible.
    ///
    /// Keeping one column prevents the table from becoming empty.
    fn toggle_all_cols(&mut self, cx: &mut Context<Self>) {
        let all_on = COLS.iter().all(|c| self.visible_cols.contains(c.0));
        self.visible_cols = if all_on {
            std::iter::once(COLS[0].0.to_string()).collect()
        } else {
            COLS.iter().map(|c| c.0.to_string()).collect()
        };
        self.persist_visible_cols(cx);
        self.resort_if_sort_hidden(cx);
    }

    /// Restore the curated view in both the saved layout and the current window: columns, their
    /// widths and order, the sort, and the table's own least volume. The other filters stay as they
    /// are, and so do the volumes set by exchange: they are the Levels tab's as much as this one's.
    fn restore_default_view(&mut self, cx: &mut Context<Self>) {
        let id = crate::persistence::table_persist::ctx_id("screener-table", true);
        self.backend.update(cx, |b, _| {
            reset_layout_to_default(&mut b.layout, &id);
            b.layout_dirty = true;
        });
        self.visible_cols = restore_visible_columns(None);
        crate::persistence::table_persist::reset(&self.table_state, cx);
        self.table_state.update(cx, |state, cx| {
            state.column_order.clear();
            cx.notify();
        });
        self.col_order_cache.clear();
        self.dvol = DEFAULT_MIN_VOL.to_string();
        let untouched = parse_vol(DEFAULT_MIN_VOL);
        self.volumes
            .update(cx, |volumes, cx| volumes.set_untouched(untouched, cx));
        self.remember(cx);
        // The saved sort was written with the rest of the layout above.
        self.apply_sort((DEFAULT_SORT.0.to_string(), DEFAULT_SORT.1), false, cx);
    }

    /// Switch a multi-core scope between one row per coin per exchange and one row per core, and
    /// persist the choice.
    ///
    /// The published rows already hold every core's line, so the switch is a new selection over
    /// them: no publication is started and no other panel is woken. "Default view" leaves this
    /// choice alone; it restores columns and sort, not the row model.
    fn set_rows_per_core(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.rows_per_core == on {
            return;
        }
        self.rows_per_core = on;
        self.backend.update(cx, |b, _| {
            b.layout.screener_rows_per_core = Some(on);
            b.layout_dirty = true;
        });
        self.filter_cached(cx);
        cx.notify();
    }

    /// Persist visible column keys in canonical `COLS` order.
    fn persist_visible_cols(&self, cx: &mut Context<Self>) {
        let list: Vec<String> = COLS
            .iter()
            .filter(|c| self.visible_cols.contains(c.0))
            .map(|c| c.0.to_string())
            .collect();
        // Screener has only the `screener-table:win` context because it is always a window. Store an
        // explicit key list, including the complete list when all columns are visible. Legacy
        // `screener_columns` is no longer written and is used only during read-side migration.
        let id = crate::persistence::table_persist::ctx_id("screener-table", true);
        crate::persistence::table_persist::set_visible(&self.backend, &id, list, cx);
        cx.notify();
    }

    /// Open the row's coin from its preferred chart member ([`Self::open_coin`]).
    fn open_chart(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix) else {
            return;
        };
        let e = row.chart_entry(&self.prepared.entries);
        let core = e.row.core;
        let market = e.row.market.clone();
        self.open_coin(core, market, cx);
    }

    /// Open `market` of `core` as the Screener's setting says ([`super::open::open_coin`]) and make it
    /// the chosen coin.
    ///
    /// The one path both opening gestures of this table take — the coin-name click and the row
    /// double-click, a name set to wait for two clicks included — so the mark cannot be set by one and forgotten by the other. The list is not
    /// scrolled: the user stays in the Screener where he was.
    ///
    /// Args:
    ///     core: Chart destination in the clicked row.
    ///     market: Canonical market name of the clicked row.
    ///     cx: Screener context, notified so the tint moves in the next frame.
    pub(super) fn open_coin(&mut self, core: CoreId, market: String, cx: &mut Context<Self>) {
        super::open::open_coin(&self.backend, (core, market.clone()), None, cx);
        self.choose((core, market), cx);
    }

    /// The coin lists the row menu's copy entries offer, taken from the rows listed now.
    ///
    /// Args:
    ///     clicked: Lead core and canonical market of the right-clicked row.
    ///
    /// Returns:
    ///     Every listed coin, and those from the top through the clicked row.
    pub(super) fn coin_lists(&self, clicked: (CoreId, &str)) -> super::coin_copy::CoinLists {
        let leads: Vec<_> = self.rows.iter().map(|row| row.lead).collect();
        super::coin_copy::coin_lists(&self.prepared.entries, &leads, clicked)
    }

    /// Render each virtual row from the same publication that owns its selected index.
    /// Keep the row track at the window edge when the column floors require scrolling.
    fn table(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = MoonPalette::active(cx);
        let rows = self.rows.clone();
        let row_count = rows.len();
        let view = cx.entity().downgrade();
        let table_rows = rows.clone();
        let prepared = self.prepared.clone();
        let sort_view = cx.entity();
        let dbl_view = cx.entity();
        let click_view = cx.entity();
        let chosen = self.chosen.clone();
        let alerted = self.alerted.markets();
        // Share one canonically ordered visible-column list between the header and row renderer.
        let visible: Rc<Vec<&'static ColDef>> = Rc::new(
            COLS.iter()
                .filter(|c| self.visible_cols.contains(c.0))
                .collect(),
        );
        let row_cols = visible.clone();
        let columns = window_columns(&visible, &self.table_state, cx);
        // Captions and logo geometry are the same for every row of this build, so they are
        // resolved once here rather than per visible row per frame.
        let mut row_style = RowStyle::new(cx, self.exchange_logos_ready);
        row_style.double_click_hint = self
            .name_waits(cx)
            .then(|| t!("screener.open.by_double_hint").to_string().into());
        let row_style = Rc::new(row_style);

        data_table_host(
            "screener-table-host",
            row_count == 0,
            // `scope_empty_text` takes precedence over every fallback, so a hidden-by-preset
            // Screener never reaches a sentence below it. Of
            // the genuine reasons, only "no session at all" asks for an action — a core hidden by
            // the preset, or connected with no book yet, must not tell the user to go connect
            // something that is already connected. And when rows WERE published and the controls
            // of the control bar left none of them — the Type and Listed lists, a text or volume
            // filter — the table says exactly that instead of claiming no data arrived. Unless
            // the Listed list is what emptied it and its answers are still on their way: then
            // "no rows match" would be false in a minute, and the table says how long instead.
            scope_marker::scope_empty_text(
                self.scope_marker.as_ref(),
                if self.sessions_total == 0 {
                    t!("screener.empty").to_string()
                } else if self.picked_cores_away {
                    t!("screener.empty_cores_away", all = t!("screener.all_cores")).to_string()
                } else if self.scope_prime.is_some() {
                    t!("common.loading").to_string()
                } else if let Some(seconds) = self.listed_wait_seconds() {
                    t!("screener.listed_collecting", n = seconds).to_string()
                } else if self.has_displayed_rows {
                    empty_filter_text(
                        self.floors,
                        &self.coin_input.read(cx).value(),
                        &self.filter_matches,
                    )
                } else {
                    t!("screener.empty_no_data").to_string()
                },
            ),
            p,
            cx,
            MoonDataTable::new("screener-table", row_count, move |ix, _window, _app| {
                let row = &table_rows[ix];
                let lead = &prepared.entries[row.lead];
                let belled = alerted::has_alert(&alerted, lead.venue.id, &lead.row.market);
                screener_row(row, &prepared, &view, p, &row_cols, &row_style, belled)
                    .selected(is_chosen(chosen.as_ref(), row, &prepared.entries))
            })
            .track_scroll(&self.rows_scroll)
            .columns(columns)
            .state(&self.table_state)
            .style(design::table_style(p))
            .on_sort(move |key, ascending, _window, app| {
                let key = key.to_string();
                sort_view.update(app, |t, cx| t.set_sort(&key, !ascending, cx));
            })
            .on_double_click_row(move |ix, _window, app| {
                dbl_view.update(app, |t, cx| t.open_chart(ix, cx));
            })
            .on_select_row(move |ix, _window, app| {
                click_view.update(app, |t, cx| t.choose_line(ix, cx));
            })
            // The only tint a row gets is the chosen-coin mark, which the row itself carries. The
            // table's own selection is a LINE number — set by a click and by the arrow, Home, End
            // and Page keys — and would light another coin after the next rebuild, beside the mark
            // and in the same colour, so the table owns none. That mode also leaves those keys
            // unhandled; `companion` gives them back.
            .controlled_row_selection(true),
        )
        .child(crate::panels::common::whole_rows::vertical_bar(
            self.rows_scroll.clone(),
            p,
        ))
        .into_any_element()
    }

    /// Build the core multi-selector over the cores the display preset shows.
    ///
    /// The shared picker Orders, Assets and Report host: an All row, a checkbox per core under its
    /// exchange, exchange rows that toggle their whole section, and the saved core groups. The
    /// Screener used to carry a single-choice list of its own, which could show every core or one
    /// and nothing in between.
    ///
    /// Args:
    ///     cx: Screener context used to read sessions, exchanges, and selection state.
    ///
    /// Returns:
    ///     The configured multi-select dropdown.
    fn source_combo(&self, cx: &Context<Self>) -> impl IntoElement {
        let (cores, venues) = {
            let b = self.backend.read(cx);
            let preset = b.display_preset(crate::workspace::DisplayOwner::Singleton);
            let venues = b.session.core_venues();
            (
                // Only the cores the Type list keeps in the table: one it has taken out must
                // not stay tickable here.
                moon_core::session::core_order::CoreOrder::new(&b.config)
                    .from_sessions(b.session.sessions(), |s| {
                        b.core_displayed(preset, s.id) && self.kind_lists(s.id, venues)
                    }),
                venues,
            )
        };
        let view = cx.entity();
        let exchange_view = view.clone();
        let extras = crate::controls::core_combo_extras(true, &view, &self.backend, cx);
        crate::controls::core_combo(
            "screener-source",
            &cores,
            venues,
            &self.sel_cores,
            crate::controls::CoreAllRowMode::ImplicitOrComplete,
            t!("screener.all_cores").to_string(),
            |n| t!("screener.cores_n", n = n).to_string(),
            160.0,
            extras,
            cx,
            move |id, app| {
                view.update(app, |this, cx| this.toggle_core(id, cx));
            },
            move |exchange_cores, app| {
                exchange_view.update(app, |this, cx| {
                    this.toggle_exchange_cores(exchange_cores, cx);
                });
            },
        )
    }

    /// Build the Filters menu: the Type list and the Listed list, as two sections of one dropdown
    /// that stays open between clicks.
    ///
    /// One button instead of two keeps the control bar narrow enough for a window beside a chart
    /// (#1423). The button counts the filters that are narrowing the table, and its tooltip names
    /// every filter's value, so a filter left on is never hidden behind the closed menu.
    ///
    /// The Type section is a tick per market kind. Coin-margined contracts are a choice of their
    /// own, as they are a value of their own in the Type column, and so is an exchange this build
    /// cannot name: with only named kinds on offer, ticking one would drop those rows with no way
    /// to ask for them back short of "all". The Listed section is a tick per answer of the Listed
    /// column; "only the one-sided coins" is two ticks, `Spot Only` and `Futures Only`, and a row
    /// whose answer is still on its way goes with unknown.
    fn filters_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let all = t!("report.filter.all").to_string();
        let type_choices = type_choices();
        let listed_choices = listed_choices();
        let active = active_filter_count(&self.type_sel, &self.listed_sel);
        let type_view = cx.entity();
        let listed_view = cx.entity();
        let mut menu = filters_dropdown(&filters_caption(active), cx).close_on_select(false);
        for row in choice_rows(
            "screener-filters-type",
            column_title("type"),
            &all,
            &type_choices,
            &self.type_sel,
            move |choice, app| type_view.update(app, |this, cx| this.toggle_type(choice, cx)),
        ) {
            menu = menu.item(row);
        }
        menu = menu.item(MoonMenuItem::separator());
        for row in choice_rows(
            "screener-filters-listed",
            column_title("listed"),
            &all,
            &listed_choices,
            &self.listed_sel,
            move |choice, app| listed_view.update(app, |this, cx| this.toggle_listed(choice, cx)),
        ) {
            menu = menu.item(row);
        }
        let tip = [
            choice_summary(column_title("type"), &all, &type_choices, &self.type_sel),
            choice_summary(
                column_title("listed"),
                &all,
                &listed_choices,
                &self.listed_sel,
            ),
        ]
        .join("\n");
        menu.trigger_tooltip(tip)
    }

    /// Seconds until the Listed answers can exist, while the table is empty because the Listed
    /// list hides rows that are still waiting for theirs; `None` otherwise.
    ///
    /// A list narrowed to `Futures Only` in the first minute after the cores connect has nothing
    /// to show yet, and that is a wait, not "no such coins". Whether it IS that case is decided
    /// with the rows, in [`Self::filter_cached`]: a table emptied by anything else is just empty.
    fn listed_wait_seconds(&self) -> Option<i64> {
        self.listed_waiting.then(|| {
            collecting_seconds(
                self.prepared.listing_settles_ms,
                moon_core::util::time::now_unix_ms_i64(),
            )
        })
    }

    /// Add the Screener's own row model to the shared column chooser.
    fn columns_menu(&self, window: &Window, cx: &Context<Self>) -> MoonDropdown {
        let view = cx.entity();
        let room = window.viewport_size().height - design::ui_px(cx, AROUND_MENU_H);
        // The row model sits with the view controls rather than the column list. The click reads
        // the current state, as the column toggles below do: the menu stays open between clicks.
        let rows_view = view.clone();
        let rows = MoonMenuItem::with_key(
            "col-rows-per-core",
            t!("screener.rows_per_core").to_string(),
        )
        .checked(self.rows_per_core)
        .on_click(move |_, _, app| {
            rows_view.update(app, |t, cx| t.set_rows_per_core(!t.rows_per_core, cx));
        });
        super::columns_menu(
            "screener-columns",
            COLS.iter(),
            &self.visible_cols,
            [rows],
            move |choice, _window, app| {
                view.update(app, |this, cx| match choice {
                    super::ColumnChoice::Default => this.restore_default_view(cx),
                    super::ColumnChoice::All => this.toggle_all_cols(cx),
                    super::ColumnChoice::Toggle(key) => this.toggle_col(key, cx),
                });
            },
            Some(room),
            cx,
        )
    }

    /// Build the control bar over the table: the core selector, the Filters menu, the Market box and the least
    /// volumes on the left, the filtered/total count, the Preview and News switches and the column menu on the right.
    /// Exact ticker mode shows `=` after the Market box.
    fn control_bar(&self, window: &Window, p: MoonPalette, cx: &Context<Self>) -> impl IntoElement {
        let toured = |stop, el: AnyElement| tour::mark(TourTarget::Screener(stop), el, window, cx);
        // Frozen render idiom (`workspace::scope_marker`): head is the formatted count, the
        // marker's facts trail it. When the window narrows, the tail yields first, then the head
        // — and the head before any control: it is the one child that only informs, so it
        // ellipsizes and keeps its whole text in a tooltip while every control stays whole.
        let count_head = market_counter(
            self.shown,
            self.total,
            self.grouped_scope.then_some(self.cores_shown),
        );
        let count = scope_marker::scope_footer(count_head, self.scope_marker.as_ref());
        let count_tip = scope_marker::scope_footer_tooltip(&count, self.scope_marker.as_ref());
        let count_text = count.head.clone();
        // The shared helper draws nothing when nothing is hidden, which is what keeps this row's
        // child count, gaps and shrink behaviour identical to its pre-feature form.
        let count_tail = scope_marker::scope_footer_tail(
            "screener-count-tail",
            count.tail,
            count_tip,
            design::t_body(cx),
            p.text_muted,
        );
        control_row(cx)
            .child(div().flex_none().child(toured(
                ScreenerStop::Cores,
                self.source_combo(cx).into_any_element(),
            )))
            .child(div().flex_none().child(self.filters_menu(cx)))
            // The Market box names itself by its placeholder while empty and by its tooltip always:
            // a caption beside it costs the bar the width a window beside a chart does not have
            // (#1423).
            .child(
                div()
                    .id("scr-coin-tip")
                    .flex_none()
                    .w(px(FILTER_BOX_W))
                    .tooltip(move |window, cx| {
                        crate::panels::common::text_tooltip(column_title("market"))(window, cx)
                    })
                    .child(crate::problem_report::covers::covered_input(
                        &self.coin_input,
                        MoonInput::new("scr-coin")
                            .state(&self.coin_input)
                            .size(design::INPUT_SIZE)
                            .cleanable(true),
                    )),
            )
            .when(
                moon_core::db::report_coin_is_exact(&self.coin_input.read(cx).value()),
                |row| {
                    row.child(
                        div()
                            .flex_none()
                            .font_family(design::mono())
                            .text_color(rgb(p.accent))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("="),
                    )
                },
            )
            .child(div().flex_none().child(self.volumes.clone()))
            .child(div().flex_1())
            // Head and tail are DIRECT children of the row, never nested in one shared wrapper —
            // nested, the wrapper would take a zero flex basis while the `flex_none` head keeps
            // painting at full width, straight over the tail.
            .child(
                div()
                    .id("screener-count")
                    .min_w_0()
                    .truncate()
                    .text_size(design::t_body(cx))
                    .text_color(rgb(p.text_muted))
                    .tooltip(crate::panels::common::text_tooltip(count_text))
                    .child(count.head),
            )
            .children(count_tail)
            .child(div().flex_none().child(toured(
                ScreenerStop::Preview,
                self.switches(window, cx).into_any_element(),
            )))
            .child(div().flex_none().child(toured(
                ScreenerStop::Columns,
                self.columns_menu(window, cx).into_any_element(),
            )))
    }

    /// The switches of what stands around the table: the preview beside it and the news under it. In a
    /// window with no room for the preview its tooltip says so; in one with no room for their captions
    /// the ticks stand alone, named by the tooltips.
    fn switches(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let captioned = bar_is_captioned(window, cx);
        let preview_tip = match self.companion.on && !self.companion.fits {
            true => t!("screener.preview.narrow"),
            false => t!("screener.preview.switch_tip"),
        };
        let news_tip = t!("screener.news.switch_tip");
        let [preview, news] = switch_captions();
        let switch = |id: &'static str, caption: String, tip: String, on, set: SetSwitch| {
            let view = cx.entity();
            div()
                .id(SharedString::from(format!("{id}-tip")))
                .flex_none()
                .tooltip(crate::panels::common::text_tooltip(tip))
                .child(
                    bar_switch(id, captioned.then_some(caption))
                        .checked(on)
                        .on_change(move |on: &bool, _window, app| {
                            let on = *on;
                            view.update(app, |this, cx| set(this, on, cx));
                        }),
                )
        };
        h_flex()
            .flex_none()
            .gap(design::ui_px(cx, BAR_GAP))
            .items_center()
            .child(switch(
                "screener-preview-switch",
                preview,
                preview_tip.to_string(),
                self.companion.on,
                Self::set_preview,
            ))
            .child(switch(
                "screener-news-switch",
                news,
                news_tip.to_string(),
                self.companion.news_on,
                Self::set_news,
            ))
    }
}

impl super::tabs::ScreenerPage for ScreenerView {
    /// Hidden, drop the refresh the table owes and the publication in flight, and start neither
    /// until it is back: the feed moves many times a second and nobody sees the result. Back on
    /// screen, rebuild at once instead of waiting out the one-second gate.
    fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown_on_screen == shown {
            return;
        }
        self.shown_on_screen = shown;
        if shown {
            self.rebuild(cx);
            cx.notify();
        } else {
            self.close_popup(cx);
            self.refresh_task = None;
            self.prepare_task = None;
            self.scope_prime = None;
        }
        self.sync_preview(cx);
    }

    /// "Remember selection" may just have been switched on: keep the bar as it stands. The rows are
    /// drawn with the click their names take.
    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        self.remember(cx);
        cx.notify();
    }

    fn close_popup(&mut self, cx: &mut Context<Self>) {
        self.volumes
            .update(cx, |volumes, cx| volumes.show(false, cx));
    }
}

impl EventEmitter<()> for ScreenerView {}
impl Focusable for ScreenerView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ScreenerView {
    /// Draw the control bar, and under it the table with what stands beside it; the window around them
    /// draws the ground.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = MoonPalette::active(cx);
        v_flex()
            .size_full()
            .text_color(moon(p.text))
            .font_family(design::mono())
            .text_size(design::t_body(cx))
            .line_height(design::line_px(cx, 14.0))
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .child(self.control_bar(window, p, cx))
            .child(design::panel_rule(
                cx,
                p,
                div()
                    .flex_none()
                    .w_full()
                    .h(px(1.0))
                    .bg(moon_alpha(p.border, 1.0)),
            ))
            .child(self.content(window, p, cx))
    }
}

/// Untick the cores the Type list takes out of the selector, where they could not be unticked.
///
/// The drop is not undone when the Type tick is removed. Only a core that has NAMED its exchange can
/// be of another kind: one still connecting, switched off, deleted or hidden by the preset is away,
/// and keeps its tick for its return.
fn drop_other_kinds(
    ticked: &mut HashSet<CoreId>,
    type_sel: &HashSet<Option<MarketKind>>,
    venues: &HashMap<CoreId, CoreVenue>,
) {
    ticked.retain(|core| {
        venues
            .get(core)
            .is_none_or(|venue| type_admits(type_sel, kind_of(Some(venue))))
    });
}

/// Whether the Type list lets a market kind through: every kind while nothing is ticked.
fn type_admits(selected: &HashSet<Option<MarketKind>>, kind: Option<MarketKind>) -> bool {
    selected.is_empty() || selected.contains(&kind)
}

/// Match the market and any visible member so a regrouped row keeps its mark.
///
/// Args:
///     mark: Core and canonical market of the chosen coin, if any.
///     row: The listed row being drawn.
///     entries: The publication referenced by the row's lead and members.
///
/// Returns:
///     `true` when the row includes the chart core for the marked market.
pub(super) fn is_chosen(
    mark: Option<&(CoreId, String)>,
    row: &SelectedRow,
    entries: &[Entry],
) -> bool {
    let lead = &entries[row.lead].row;
    mark.is_some_and(|(core, market)| {
        lead.market == *market
            && (lead.core == *core
                || row.group.as_ref().is_some_and(|group| {
                    group
                        .members
                        .iter()
                        .any(|&index| entries[index].row.core == *core)
                }))
    })
}

/// The row a tab keeps its controls in, under the tab strip. Both tabs draw theirs from this one, so the
/// controls stay in place when the trader goes from one to the other: a row is as high as the timeframes
/// of the Levels tab, the tallest control either has (the height of `MoonSegmentedControl`).
pub(in crate::screener) fn control_row(cx: &App) -> Div {
    let tokens = MoonTheme::active_tokens(cx);
    let tallest = tokens.fit_band(tokens.tier_band_base(26.0, |m| m.line_height), 14.0);
    h_flex()
        .flex_none()
        .w_full()
        .items_center()
        .gap(design::ui_px(cx, BAR_GAP))
        .px(design::ui_px(cx, BAR_PAD_X))
        .py(design::ui_px(cx, BAR_PAD_Y))
        .min_h(px(tallest) + design::ui_px(cx, 2.0 * BAR_PAD_Y))
}

/// Format the market count, adding the number of represented cores in a multi-core scope.
fn market_counter(shown: usize, total: usize, cores: Option<usize>) -> String {
    let count = format!("{shown} / {total} {}", t!("screener.coins"));
    if let Some(n) = cores {
        let key = plural_key("screener.count_cores", n as u64);
        let cores = t!(key.as_str(), n = n);
        format!("{count} · {cores}")
    } else {
        count
    }
}

/// Group by the selector's admitted sessions, including cores awaiting their first publication,
/// unless the trader chose one row per core.
fn grouped_scope(admitted: &HashMap<CoreId, Option<usize>>, rows_per_core: bool) -> bool {
    !rows_per_core && admitted.len() > 1
}

/// Explain the empty result using the filters that can account for it; `floors` are the least volumes
/// of the cores shown.
fn empty_filter_text(floors: Spread, query: &str, matches: &FilterMatches) -> String {
    let volume_alone = matches.without_volume;
    // Use the generic filter message while armed. The detailed one repeats arbitrary input.
    let query_too =
        !query.trim().is_empty() && !matches.market && !crate::problem_report::covers::active();
    let text = match floors {
        Spread::Same(floor) if floor > 0.0 && volume_alone => {
            t!("screener.empty_vol_filter", vol = floor_text(floor))
        }
        Spread::Same(floor) if floor > 0.0 && query_too => t!(
            "screener.empty_query_and_vol",
            query = query,
            vol = floor_text(floor)
        ),
        Spread::Differ(_) if volume_alone => t!("screener.empty_vol_differs"),
        Spread::Differ(_) if query_too => {
            t!("screener.empty_query_and_vol_differs", query = query)
        }
        _ => t!("screener.empty_filtered"),
    };
    text.to_string()
}

/// Tick or untick one choice of a list whose empty selection means "all".
///
/// Ticking the last unticked choice collapses back to the empty selection: every choice ticked
/// IS "all", and keeping it as an explicit full set would leave the All row unticked over a table
/// that shows everything.
///
/// Args:
///     selected: The ticked choices; empty for all.
///     choice: The choice clicked, or `None` for the All row, which clears the selection.
///     universe: How many choices the list offers.
pub(super) fn toggle_choice<T: Copy + Eq + std::hash::Hash>(
    selected: &mut HashSet<T>,
    choice: Option<T>,
    universe: usize,
) {
    let Some(choice) = choice else {
        selected.clear();
        return;
    };
    if !selected.remove(&choice) {
        selected.insert(choice);
    }
    if selected.len() >= universe {
        selected.clear();
    }
}

/// One line of the Filters tooltip: the list's column title, then "all", the one ticked choice,
/// or how many.
///
/// Args:
///     title: The column the list filters, as its header spells it.
///     all: The word for an empty selection.
///     choices: Every choice with its caption, in menu order.
///     selected: The ticked choices.
pub(super) fn choice_summary<T: Copy + Eq + std::hash::Hash>(
    title: &str,
    all: &str,
    choices: &[(T, String)],
    selected: &HashSet<T>,
) -> String {
    let mut ticked = choices
        .iter()
        .filter(|(choice, _)| selected.contains(choice));
    match (ticked.next(), selected.len()) {
        (None, _) => choice_caption(title, all),
        (Some((_, label)), 1) => choice_caption(title, label),
        (Some(_), count) => choice_caption(title, &count.to_string()),
    }
}

/// One `title: value` caption: a filter's tooltip line, or the Filters button with its count.
///
/// The title stays in front because the filters share one menu: a bare "All" would not say which
/// of them it speaks for.
fn choice_caption(title: &str, value: &str) -> String {
    format!("{title}: {value}")
}

/// How many filters of the Filters menu are narrowing the table: a ticked Type list and a ticked
/// Listed list, one each.
fn active_filter_count(
    type_sel: &HashSet<Option<MarketKind>>,
    listed_sel: &HashSet<Listing>,
) -> usize {
    usize::from(!type_sel.is_empty()) + usize::from(!listed_sel.is_empty())
}

/// How many filters the Filters menu holds: Type and Listed.
const FILTER_COUNT: usize = 2;

/// The Filters button's caption: the bare word while nothing narrows the table, the word and the
/// number of active filters otherwise.
pub(super) fn filters_caption(active: usize) -> String {
    let title = t!("screener.filters").to_string();
    if active == 0 {
        title
    } else {
        choice_caption(&title, &active.to_string())
    }
}

/// Every caption the Filters button can show, so it is sized once for the longest of them.
pub(super) fn filters_captions() -> Vec<String> {
    (0..=FILTER_COUNT).map(filters_caption).collect()
}

/// Design-unit width the Filters button never goes below, however short its caption is.
const FILTERS_TRIGGER_MIN_W: f32 = 64.0;
/// Design-unit bounds of the open Filters menu: room for the longest answer, never a banner.
const FILTERS_MENU_W: (f32, f32) = (130.0, 320.0);

/// Design-unit width of the Filters button: its longest caption, measured by the component.
pub(super) fn filters_trigger_w(cx: &App) -> f32 {
    let captions = filters_captions();
    crate::controls::trigger_fit::widest_design(
        cx,
        captions.iter().map(String::as_str),
        MoonButtonSize::density(cx),
        FILTERS_TRIGGER_MIN_W,
    )
}

/// The Filters dropdown with its button configured and no rows yet.
///
/// The button keeps ONE width whatever it reads, as the core selector's does: the menu stays
/// open across clicks, and a button that resized with each tick would move the open menu and
/// every control after it.
///
/// Args:
///     caption: What the button reads ([`filters_caption`]).
///     cx: Application context, for the button's density and text metrics.
pub(super) fn filters_dropdown(caption: &str, cx: &App) -> MoonDropdown {
    let width = filters_trigger_w(cx);
    MoonDropdown::new("screener-filters")
        .label(caption.to_string())
        .trigger_caret(true)
        .trigger_variant(MoonButtonVariant::Soft)
        .trigger_size(MoonButtonSize::density(cx))
        .fit_trigger_width(width, width)
        .fit_menu_width(FILTERS_MENU_W.0, FILTERS_MENU_W.1)
}

/// What a switch of the control bar turns on or off.
type SetSwitch = fn(&mut ScreenerView, bool, &mut Context<ScreenerView>);

/// The captions of the control bar's switches, in the order they stand.
fn switch_captions() -> [String; 2] {
    [
        t!("screener.preview.switch").to_string(),
        t!("screener.news.title").to_string(),
    ]
}

/// A switch of the control bar with nothing wired to it yet, its tick alone without a `caption`.
fn bar_switch(id: &'static str, caption: Option<String>) -> MoonCheckbox {
    caption
        .into_iter()
        .fold(MoonCheckbox::new(id), MoonCheckbox::label)
}

/// Rendered width of that switch, in pixels.
fn bar_switch_w(caption: Option<&str>, cx: &App) -> f32 {
    use crate::panels::common::{CHECKBOX_METRICS, COMPACT_CHECKBOX_WEIGHT};
    let label = caption.map_or(0.0, |caption| {
        design::ui_value(cx, CHECKBOX_METRICS.gap)
            + design::ui_text_width_zoomed(
                cx,
                caption,
                CHECKBOX_METRICS.font,
                COMPACT_CHECKBOX_WEIGHT,
                false,
            )
    });
    design::ui_value(cx, CHECKBOX_METRICS.mark) + label
}

/// One multi-select section of the Filters menu: its title, an All row and a tick per choice.
///
/// The same row idiom as the core selector and the column menu, so they read as one family.
///
/// Args:
///     id: Key prefix of the section's rows.
///     title: The column the section filters, as its header spells it.
///     all: The word for an empty selection.
///     choices: Every choice with its caption, in menu order.
///     selected: The ticked choices; empty for all.
///     on_toggle: Called with the clicked choice, or `None` for the All row.
fn choice_rows<T, F>(
    id: &'static str,
    title: &str,
    all: &str,
    choices: &[(T, String)],
    selected: &HashSet<T>,
    on_toggle: F,
) -> Vec<MoonMenuItem>
where
    T: Copy + Eq + std::hash::Hash + 'static,
    F: Fn(Option<T>, &mut App) + Clone + 'static,
{
    let all_on = selected.is_empty();
    let toggle_all = on_toggle.clone();
    let mut rows = vec![
        MoonMenuItem::label(title.to_string()),
        MoonMenuItem::with_key(format!("{id}-all"), all.to_string())
            .checked(all_on)
            .selected(all_on)
            .on_click(move |_, _, app| toggle_all(None, app)),
    ];
    for (index, (choice, label)) in choices.iter().enumerate() {
        let on = selected.contains(choice);
        let toggle = on_toggle.clone();
        let choice = *choice;
        rows.push(
            MoonMenuItem::with_key(format!("{id}-{index}"), label.clone())
                .checked(on)
                .selected(on)
                .on_click(move |_, _, app| toggle(Some(choice), app)),
        );
    }
    rows
}

/// The bit one Listed answer occupies in [`CoinQuery`]'s mask.
///
/// An answer still on its way shares the bit of unknown: neither is an answer, the list has one
/// tick for "no answer", and a waiting row must not vanish from under it for a minute.
fn listing_bit(listing: Listing) -> u8 {
    match listing {
        Listing::Both => 1,
        Listing::SpotOnly => 2,
        Listing::FuturesOnly => 4,
        Listing::Unknown | Listing::Pending => 8,
    }
}

/// Whole seconds left until the waiting Listed answers settle, never under one.
///
/// The line this feeds is drawn only while some row is still waiting, and the book that settles
/// them lands a few seconds after the moment it names: "0 s left" over a table still waiting
/// would be wrong about exactly those seconds.
///
/// Args:
///     settles_ms: When the last answer is expected, in Unix milliseconds.
///     now_ms: Current Unix time in milliseconds, on the same clock.
pub(super) fn collecting_seconds(settles_ms: Option<i64>, now_ms: i64) -> i64 {
    settles_ms.map_or(1, |settles| {
        (settles.saturating_sub(now_ms).saturating_add(999) / 1000).max(1)
    })
}

/// The market kind of the venue a core is connected to, or `None` for one this build cannot name.
fn kind_of(venue: Option<&CoreVenue>) -> Option<MarketKind> {
    venue
        .and_then(CoreVenue::resolved)
        .map(|resolved| resolved.kind)
}

/// What the table shows about one core's venue: the caption every core list prints, its brand's
/// logo, and its market kind.
pub(crate) fn entry_venue(venue: &CoreVenue) -> EntryVenue {
    EntryVenue {
        id: Some(venue.id),
        private: crate::problem_report::covers::private_venue(venue),
        label: if venue.is_nameable() {
            crate::controls::venue_label(venue).into()
        } else {
            SharedString::default()
        },
        brand: venue.brand(),
        kind: kind_of(Some(venue)),
    }
}

/// Normalize a provider's markets once while preserving member order and account identity.
fn entries_for(
    rows: Vec<moon_core::market::SharedScreenerRow>,
    names: &HashMap<CoreId, SharedString>,
) -> Vec<Entry> {
    use std::sync::Arc;
    let mut search_text: HashMap<usize, (Arc<str>, Arc<str>)> = HashMap::new();
    rows.into_iter()
        .map(|row| {
            let (market_uc, coin_uc) = search_text
                .entry(Arc::as_ptr(&row.market_data) as usize)
                .or_insert_with(|| {
                    (
                        row.market.to_uppercase().into(),
                        row.coin.to_uppercase().into(),
                    )
                })
                .clone();
            let core_name = names
                .get(&row.core)
                .cloned()
                .unwrap_or_else(|| SharedString::from(format!("#{}", row.core)));
            Entry {
                row,
                core_name,
                market_uc,
                coin_uc,
                // Attached by the caller, which holds the session's venue map; a row built here
                // alone belongs to a core nobody has identified.
                venue: EntryVenue::default(),
            }
        })
        .collect()
}

/// The Market box text in both spellings it can legitimately mean, uppercased, with the
/// exact-mode trailing space kept.
///
/// Why two: a Latin ticker typed on the Russian layout (`ыиук`) means `SBER`, while a coin whose
/// real name is Cyrillic (`ОФЗ 26254` on a T-Invest core) is only reachable by the text as typed.
/// Folding alone made every Cyrillic name unfindable (#1303).
///
/// It also carries the other per-ROW test of the control bar, the Listed list, so the selection pass
/// takes the row-level controls as one value. The Type list is not here: it is decided per core,
/// with the source selector.
pub(super) struct CoinQuery {
    /// The query as typed, uppercased.
    typed: String,
    /// The Russian-layout keys mapped to Latin, uppercased; `None` when that changes nothing.
    folded: Option<String>,
    /// The Listed answers a row may carry, one bit each; zero for every answer.
    listed: u8,
}

impl CoinQuery {
    /// Builds both spellings from the raw box text, with every Listed answer admitted.
    pub(super) fn new(raw: &str) -> Self {
        let typed = raw.to_uppercase();
        let folded = crate::controls::coin_search::normalize_layout(raw).to_uppercase();
        let folded = (folded != typed).then_some(folded);
        Self {
            typed,
            folded,
            listed: 0,
        }
    }

    /// Narrows the rows to the ticked Listed answers; an empty selection is every answer.
    pub(super) fn listed_in(mut self, selected: &HashSet<Listing>) -> Self {
        self.listed = selected
            .iter()
            .fold(0, |mask, listing| mask | listing_bit(*listing));
        self
    }

    /// Whether a row passes the Listed list: every row while nothing is ticked, and otherwise
    /// only a row carrying one of the ticked answers.
    pub(super) fn admits_listing(&self, listing: Listing) -> bool {
        self.listed == 0 || self.listed & listing_bit(listing) != 0
    }

    /// True when the box is empty, so no row is filtered out BY ITS TEXT; the Listed list is
    /// asked separately, through [`Self::admits_listing`].
    pub(super) fn is_empty(&self) -> bool {
        self.typed.is_empty()
    }
}

/// Match either spelling of the query, admitting only the ticker and its `_` tails in exact mode.
pub(super) fn matches_coin_filter(entry: &Entry, query: &CoinQuery) -> bool {
    matches_one_spelling(entry, &query.typed)
        || query
            .folded
            .as_deref()
            .is_some_and(|folded| matches_one_spelling(entry, folded))
}

/// Match one uppercased spelling against the market, the coin and the coin's identity.
///
/// The identity is what makes the exact form useful across exchanges: `BONK ` finds Bybit's
/// `1kBONK` and Binance's `1000BONK`, which neither the market nor the token spells exactly.
fn matches_one_spelling(entry: &Entry, filter_uc: &str) -> bool {
    let exact = moon_core::db::report_coin_is_exact(filter_uc);
    let query = filter_uc.trim();
    let matches = |text: &str| {
        if exact {
            text == query
                || text
                    .strip_prefix(query)
                    .is_some_and(|tail| tail.starts_with('_'))
        } else {
            text.contains(query)
        }
    };
    matches(&entry.market_uc) || matches(&entry.coin_uc) || matches(&entry.row.identity)
}

#[cfg(test)]
pub(super) mod tests;
