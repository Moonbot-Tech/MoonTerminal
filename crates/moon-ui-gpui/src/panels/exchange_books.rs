//! Other venues' order books on the price grid of the group's Main chart.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{Context, Entity, FocusHandle, ScrollHandle, WeakEntity, Window};
use moon_core::session::CoreId;
use moon_ui::DockArea;

use super::RenderGate;
use super::chart::click_series::ClickSeries;
use crate::Backend;
use adapter::{BooksViewModel, Catalog, Grid, Instrument, Ledger, RowBinding};
use columns::VenueKey;
use lifecycle::OrderStatus;

mod adapter;
mod columns;
mod grid;
mod lifecycle;
mod panel;
mod view;

#[cfg(test)]
mod tests;

/// One group-local reader. Closing or detaching it ends this instance's feedback and leases.
pub struct ExchangeBooksPanel {
    backend: Entity<Backend>,
    group: String,
    gate: RenderGate,
    focus: FocusHandle,
    dock: Option<WeakEntity<DockArea>>,
    scroll: ScrollHandle,
    ledger: Ledger,
    catalog: Catalog,
    picks: HashMap<VenueKey, CoreId>,
    status: HashMap<VenueKey, OrderStatus>,
    click: ClickSeries,
    last_press: Option<RowBinding>,
    last_grid: Option<(Instrument, Grid)>,
    model: BooksViewModel,
    started: Instant,
    catalog_dirty: bool,
    market_dirty: bool,
}

impl ExchangeBooksPanel {
    /// Start a reader shared by docked and detached hosts. The weak timer also runs off screen.
    pub(crate) fn new(
        backend: Entity<Backend>,
        group: String,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut panel = Self {
            backend: backend.clone(),
            group,
            gate: RenderGate::default(),
            focus: cx.focus_handle(),
            dock: None,
            scroll: ScrollHandle::new(),
            ledger: Ledger::default(),
            catalog: Catalog::default(),
            picks: HashMap::new(),
            status: HashMap::new(),
            click: ClickSeries::default(),
            last_press: None,
            last_grid: None,
            model: BooksViewModel::default(),
            started: Instant::now(),
            catalog_dirty: true,
            market_dirty: true,
        };
        // Account readiness, order sizes and core ordering can change independently of prices.
        cx.observe(&backend, |this, _, _| this.catalog_dirty = true)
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
        cx.on_release(|this, cx| {
            this.backend
                .update(cx, |b, _| this.ledger.sync(b, Default::default()));
        })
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
}
