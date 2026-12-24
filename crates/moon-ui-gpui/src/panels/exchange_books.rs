//! Other venues' order books on the price grid of the group's Main chart.

use std::collections::{HashMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use gpui::{AppContext, Context, Entity, FocusHandle, ScrollHandle, WeakEntity, Window};
use moon_core::config::{AppConfig, BookKind};
use moon_core::session::{CoreId, CoreStore};
use moon_core::venue::CoreVenue;
use moon_ui::DockArea;

use super::RenderGate;
use super::chart::click_series::ClickSeries;
use crate::Backend;
use adapter::{BooksViewModel, Catalog, Grid, Instrument, Ledger, RowBinding};
use columns::VenueKey;
use lifecycle::OrderStatus;

mod access;
mod adapter;
mod alignment;
mod columns;
mod depth;
mod grid;
mod header;
mod lifecycle;
mod menu;
mod panel;
mod picker;
mod pointer;
mod strip;
mod venues;
mod view;

pub(crate) use pointer::place_in_hovered_book;

#[cfg(test)]
mod tests;

/// Fold the inputs to column selection without sorting the roster, cloning names or searching
/// catalogs. For a USD preset only the availability of the conversion rate matters.
fn eligibility_fingerprint(
    config: &AppConfig,
    store: &CoreStore,
    venues: &HashMap<CoreId, CoreVenue>,
    group: &str,
    can_price: impl Fn(CoreId) -> bool,
) -> u64 {
    let mut sig = DefaultHasher::new();
    config.core_sort.hash(&mut sig);
    let shared = config.group_ref(group).map(|group| &group.trade);
    for server in &config.servers {
        let id = server.id;
        (
            id,
            server.uid,
            &server.name,
            &server.group,
            server.active,
            server.workspace_membership,
        )
            .hash(&mut sig);
        store
            .core(id)
            .map(|data| {
                (
                    std::mem::discriminant(&data.status),
                    data.operation_incarnation(),
                    data.sys.extreme_memory_mode,
                )
            })
            .hash(&mut sig);
        // ExchangeId already distinguishes HIP-3 markets. Captions are display-only.
        venues.get(&id).map(|venue| venue.id).hash(&mut sig);
        if server.group == group {
            let trade = server
                .trade
                .as_ref()
                .filter(|_| server.own_trade_config)
                .or(shared);
            trade
                .map(|trade| {
                    let sizes = &trade.order_sizes_usd;
                    let slot = trade.order_size_sel.min(sizes.len() - 1);
                    (slot, sizes[slot].to_bits())
                })
                .hash(&mut sig);
            can_price(id).hash(&mut sig);
        }
    }
    sig.finish()
}

/// Backend activity must neither repeat a catalog pass nor cancel a pending workspace wake.
fn observe_eligibility(previous: &mut u64, current: u64, dirty: &mut bool) {
    if *previous != current {
        *previous = current;
        *dirty = true;
    }
}

/// One group-local reader. Closing or detaching it ends this instance's feedback and leases.
pub struct ExchangeBooksPanel {
    backend: WeakEntity<Backend>,
    group: String,
    gate: RenderGate,
    focus: FocusHandle,
    dock: Option<WeakEntity<DockArea>>,
    scroll: ScrollHandle,
    menu: Entity<menu::Menu>,
    picker: Option<picker::Opened>,
    /// What a trading key finds under the pointer.
    areas: pointer::Areas,
    rows: pointer::Rows,
    /// Lone-modifier bindings in the panel's own window.
    modifier_watch: moon_ui::MoonHotkeyModifierWatch,
    kind: Entity<Option<BookKind>>,
    width: f32,
    band: Option<alignment::Band>,
    release_inset: Option<alignment::ReleaseInset>,
    tracking: bool,
    ledger: Ledger,
    catalog: Catalog,
    status: HashMap<VenueKey, OrderStatus>,
    click: ClickSeries,
    last_press: Option<RowBinding>,
    last_grid: Option<(Instrument, Grid)>,
    model: BooksViewModel,
    started: Instant,
    catalog_dirty: bool,
    market_dirty: bool,
    #[cfg(test)]
    bench: Option<tests::keys::Bench>,
}

impl ExchangeBooksPanel {
    /// The tab, overflow, chooser, detach and close need more room than a single venue.
    pub(crate) const MIN_WIDTH: f32 = 254.;

    /// Start a reader shared by docked and detached hosts. The weak timer also runs off screen.
    pub(crate) fn new(
        backend: Entity<Backend>,
        group: String,
        info: Option<&moon_ui::PanelInfo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let b = backend.read(cx);
        let saved = Self::initial_kind(info, &b.detached, &group);
        let kind = b
            .preset_books
            .get(&group)
            .and_then(|kind| kind.upgrade())
            .unwrap_or_else(|| cx.new(|_| saved));
        backend.update(cx, |b, _| {
            b.preset_books.insert(group.clone(), kind.downgrade());
        });
        cx.observe(&kind, |this, _, cx| this.style_changed(cx))
            .detach();
        let mut panel = Self::reader(backend.downgrade(), group, kind, cx);
        // The modifier state a returning window is told again is not a press.
        cx.observe_window_activation(window, |this, window, _| {
            if !window.is_window_active() {
                this.modifier_watch.forget();
            }
        })
        .detach();
        cx.subscribe(&panel.menu, |this, _, edit: &venues::Edit, cx| {
            let _ = this.backend.update(cx, |b, _| {
                let prefs = b
                    .layout
                    .book_venues
                    .get_or_insert_with(|| this.model.chooser.prefs.clone());
                venues::edit(prefs, edit.clone(), &this.model.venues);
                b.layout_dirty = true;
            });
            this.catalog_dirty = true;
            this.poll(cx);
            this.menu.update(cx, |menu, cx| {
                menu.reveal();
                cx.notify();
            });
            cx.notify();
        })
        .detach();
        let fingerprint = |b: &Backend, group: &str| {
            let source = b.session.market_source();
            eligibility_fingerprint(
                &b.config,
                b.session.store(),
                b.session.core_venues(),
                group,
                |id| {
                    b.session
                        .core_base(id)
                        .and_then(|base| source.currency_usd_rate(id, base))
                        .is_some()
                },
            )
        };
        let mut previous = fingerprint(backend.read(cx), &panel.group);
        cx.observe(&backend, move |this, backend, cx| {
            let current = fingerprint(backend.read(cx), &this.group);
            observe_eligibility(&mut previous, current, &mut this.catalog_dirty);
        })
        .detach();
        let workspace = backend.read(cx).workspace_revision();
        cx.observe(&workspace, |this, _, cx| {
            this.catalog.invalidate();
            this.catalog_dirty = true;
            this.poll(cx);
        })
        .detach();
        let catalog = backend.read(cx).market_catalog_revision();
        cx.observe(&catalog, |this, _, _| {
            // Routing may change even if the provider's catalog count stays still.
            this.catalog.invalidate();
            this.catalog_dirty = true;
            this.market_dirty = true;
        })
        .detach();
        let data = backend.read(cx).market_data_revision();
        cx.observe(&data, |this, _, _| this.market_dirty = true)
            .detach();
        // The feed may go quiet after an enqueue or before a subscription installs its view.
        // Sample at the RenderGate floor so both cases make progress without a render callback.
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                executor.timer(Duration::from_millis(250)).await;
                if this.update(cx, |this, cx| this.poll(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        panel.poll(cx);
        panel
    }

    /// The reader owns its chart reservation even if the dock drops it without on_removed.
    fn reader(
        backend: WeakEntity<Backend>,
        group: String,
        kind: Entity<Option<BookKind>>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|this, cx| {
            this.stop_tracking(cx);
            let _ = this
                .backend
                .update(cx, |b, _| this.ledger.sync(b, Default::default()));
        })
        .detach();
        let this = cx.weak_entity();
        let _ = backend.update(cx, |b, _| {
            b.book_panels.retain(|panel| panel.upgrade().is_some());
            b.book_panels.push(this);
        });
        let areas = pointer::Areas::default();
        Self {
            backend,
            group,
            gate: RenderGate::default(),
            focus: cx.focus_handle(),
            dock: None,
            scroll: ScrollHandle::new(),
            menu: cx.new(|cx| {
                let mut menu = menu::Menu::new(cx);
                menu.areas = areas.clone();
                menu
            }),
            picker: None,
            areas,
            rows: Default::default(),
            modifier_watch: Default::default(),
            kind,
            width: 0.,
            band: None,
            release_inset: None,
            tracking: false,
            ledger: Ledger::default(),
            catalog: Catalog::default(),
            status: HashMap::new(),
            click: ClickSeries::default(),
            last_press: None,
            last_grid: None,
            model: BooksViewModel::default(),
            started: Instant::now(),
            catalog_dirty: true,
            market_dirty: true,
            #[cfg(test)]
            bench: None,
        }
    }
}
