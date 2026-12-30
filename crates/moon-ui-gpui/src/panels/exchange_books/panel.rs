//! Dock integration, timer-driven sampling and guarded press dispatch for exchange books.

use gpui::*;
use moon_core::config::{BookKind, HotkeysConfig, Placement};
use moon_core::session::CoreId;
use moon_ui::{DockArea, DockEvent, Panel, PanelEvent, PanelState};

use super::ExchangeBooksPanel;
use super::access::CoreAccess;
use super::adapter::{BookFeed, RowBinding};
use super::{
    header::{self, Header},
    view,
};
use crate::display_text::flatten_lines;
use crate::panels::chart::click_series::{ClickSeries, CloseMarks};
use crate::panels::chart::{
    BookOrderSent, ChartPanel, TradeMouseButton, placement_intent, screen_pos, send_book_order,
};
use crate::persistence::{dock_persist, panel_meta};

impl ExchangeBooksPanel {
    /// Publish only dock visibility. A parked reader can stay alive across many mode changes.
    fn publish_visibility(&self, active: bool, cx: &mut Context<Self>) {
        if self.name != Self::NAME || self.dock.is_none() {
            return;
        }
        let book = cx.weak_entity();
        let _ = self.backend.update(cx, |b, cx| {
            let Some(hosts) = b.preset_charts.get_mut(&self.group) else {
                return;
            };
            let current = hosts
                .visible_book
                .as_ref()
                .is_some_and(|p| p.entity_id() == book.entity_id());
            if current != active {
                hosts.visible_book = active.then_some(book);
                if hosts.legacy_hidden {
                    cx.notify();
                }
            }
        });
    }

    /// Stable dock key shared between the reconstructed panel and its saved group payload.
    pub(super) const NAME: &'static str = "ExchangeBooks";

    /// The group's Main target supplies the instrument again on restore.
    pub(crate) fn saved_state(group: &str, kind: impl Into<Option<BookKind>>) -> PanelState {
        let mut state = dock_persist::panel_state_with_group(Self::NAME, group);
        if let Some(kind) = kind.into()
            && let moon_ui::PanelInfo::Panel(payload) = &mut state.info
        {
            payload["book_kind"] = serde_json::json!(kind);
        }
        state
    }

    /// Missing choices, including old version-eight dumps, track the chart.
    pub(crate) fn saved_kind(info: &moon_ui::PanelInfo) -> Option<BookKind> {
        let moon_ui::PanelInfo::Panel(payload) = info else {
            return None;
        };
        serde_json::from_value(payload.get("book_kind")?.clone()).ok()
    }

    /// Repinning constructs the reader before removing the detached window record.
    pub(crate) fn initial_kind(
        info: Option<&moon_ui::PanelInfo>,
        detached: &[crate::window::detached::DetachedSpec],
        group: &str,
    ) -> Option<BookKind> {
        info.and_then(Self::saved_kind).or_else(|| {
            detached
                .iter()
                .find(|spec| spec.key_ref() == (group, Self::NAME))
                .and_then(|spec| spec.book_kind)
        })
    }

    /// Presets and pointer clicks update the same panel-local choice.
    pub(crate) fn select_kind(
        style: &Entity<Option<BookKind>>,
        kind: Option<BookKind>,
        cx: &mut App,
    ) {
        if *style.read(cx) != kind {
            style.update(cx, |current, cx| {
                *current = kind;
                cx.notify();
            });
        }
    }

    /// Persist the change in the host currently responsible for this panel.
    pub(super) fn style_changed(&mut self, cx: &mut Context<Self>) {
        self.click.reset();
        self.last_press = None;
        self.poll(cx);
        if self
            .backend
            .upgrade()
            .is_some_and(|b| self.owns_settings(b.read(cx)))
        {
            self.refresh_toolbar(cx);
            cx.notify();
            return;
        }
        if let Some(dock) = self.dock.as_ref().and_then(|d| d.upgrade()) {
            dock.update(cx, |_, cx| {
                cx.emit(DockEvent::LayoutChanged);
                cx.notify();
            });
        } else {
            let kind = *self.kind.read(cx);
            let _ = self.backend.update(cx, |b, _| {
                if let Some(spec) = b
                    .detached
                    .iter_mut()
                    .find(|spec| spec.key_ref() == (self.group.as_str(), Self::NAME))
                {
                    spec.book_kind = kind;
                    b.detached_dirty = true;
                    if b.presets_writable {
                        b.presets_dirty |=
                            crate::shell::presets::remember_book(&mut b.presets, &self.group, kind);
                    }
                }
            });
        }
        cx.notify();
    }

    /// Persist only the user's decision, even if it matches the active chart today.
    pub(crate) fn resolve_kind(choice: Option<BookKind>, chart: Option<BookKind>) -> BookKind {
        choice.or(chart).unwrap_or(BookKind::Ladder)
    }

    /// A legacy preset may change its own style while the block has an independent override.
    fn style_handle(&self, cx: &App) -> &Entity<Option<BookKind>> {
        if self
            .backend
            .upgrade()
            .is_some_and(|b| self.owns_settings(b.read(cx)))
        {
            &self.block_kind
        } else {
            &self.kind
        }
    }

    /// The bare book inherits its dock or window style when the block overrides other fields.
    fn effective_kind(&self, source: &super::source::Source, cx: &App) -> BookKind {
        let choice = (*self.style_handle(cx).read(cx)).or(*self.kind.read(cx));
        let chart = source.host.as_ref().map(|tabs| tabs.read(cx).book_kind(cx));
        Self::resolve_kind(choice, chart)
    }

    /// Resolve the displayed variant once for both the inspector and the book's own toggle.
    pub(crate) fn displayed_kind(&self, cx: &App) -> BookKind {
        self.effective_kind(&self.source(cx), cx)
    }

    /// Use the same market, size and actions in the space left by the editor's title.
    pub(crate) fn scene_header(&self, width: f32, cx: &App) -> Div {
        Header::measure(&self.model, width, true, cx).line(
            &self.model.pair,
            header::switch(self.style_handle(cx), self.displayed_kind(cx)),
            self.menu.clone(),
            cx,
        )
    }

    /// A suspended manual panel must not subscribe or trade through a different workspace.
    pub(super) fn installed(&self, b: &crate::Backend) -> bool {
        self.preview.is_none()
            && !self.removed
            && (b.workspace_mode(&self.group) == moon_core::config::WorkspaceMode::Classic
                || (self.dock.is_some()
                    && b.auto_dock_topology()
                        .is_some_and(|tree| tree.panel_names().contains(&self.name))))
    }

    /// Toolbar content is owned by the dock and is not redrawn by a panel-only notify.
    fn refresh_toolbar(&self, cx: &mut App) {
        if let Some(dock) = self.dock.as_ref().and_then(|d| d.upgrade()) {
            cx.defer(move |cx| dock.update(cx, |_, cx| cx.notify()));
        }
    }

    /// Only live readers reconcile leases. Scene readers sample the same feed while visible.
    pub(super) fn poll(&mut self, cx: &mut Context<Self>) {
        let visible = !self.gate.defer_if_inactive();
        if self.preview.is_some() && !visible {
            return;
        }

        let half_rows = view::half_rows(&self.scroll, cx);
        let now = self.started.elapsed().as_millis() as u64;
        let Some(backend) = self.backend.upgrade() else {
            return;
        };
        if self.preview.is_none() && !self.installed(backend.read(cx)) {
            backend.update(cx, |b, _| self.ledger.sync(b, Default::default()));
            self.stop_tracking(cx);
            self.click.reset();
            self.last_press = None;
            self.catalog_dirty = true;
            self.market_dirty = true;
            return;
        }
        let selected = self.source(cx);
        let moved = visible && self.sync_plot(&selected, cx);
        let mut reset_axis = false;
        let style = self
            .settings(backend.read(cx))
            .and_then(|books| books.style);
        if *self.block_kind.read(cx) != style {
            self.block_kind.update(cx, |choice, _| *choice = style);
        }
        let kind = self.effective_kind(&selected, cx);
        // The timer owns the style, the host render owns the palette. A scene may
        // be previewing colours that deliberately differ from the committed workspace.
        let bars = kind == BookKind::Bars;
        let style_changed = visible && self.model.depth_theme.is_some() != bars;
        let depth_theme =
            (visible && bars).then(|| backend.read(cx).workspace_chart_theme(&self.group));
        let palette_changed = visible && self.polled_depth_theme.as_ref() != depth_theme;
        if palette_changed {
            self.polled_depth_theme = depth_theme.cloned();
        }
        let mut header_changed = style_changed;
        let mut chooser_changed = false;
        let notify = backend.update(cx, |b, bcx| {
            if self.catalog_dirty
                || b.layout.book_venues != self.resolved_venues
                || self.source_changed(&selected)
                || self.catalog.books_changed(selected.drawn(b, &self.group))
            {
                let source = b.session.market_source();
                let mut model =
                    self.catalog
                        .resolve(b, &source, &self.group, &selected, self.preferences(b));
                chooser_changed = true;
                header_changed |= model.pair != self.model.pair || model.size != self.model.size;
                if !self.owns_settings(b) && model.chooser.remember_new(&mut b.layout.book_venues) {
                    b.layout_dirty = true;
                }
                self.resolved_venues.clone_from(&b.layout.book_venues);
                model.retain_offline(&self.model);
                if self.preview.is_none() {
                    self.ledger.sync(b, model.desired());
                }
                if model.instrument != self.model.instrument {
                    reset_axis = true;
                    self.click.reset();
                    self.last_press = None;
                    self.last_grid = None;
                } else {
                    model.take_depth(&mut self.model);
                }
                model.depth_theme = self.model.depth_theme.take();
                self.model = model;
                self.catalog_dirty = false;
            }
            if visible {
                if self.preview.is_none() {
                    self.sync_pending(b.session.store(), bcx);
                }
                if self.model.depth_theme.is_some() != bars {
                    self.model
                        .apply_kind(kind, b.workspace_chart_theme(&self.group));
                }
                self.model.sample(
                    &BookFeed::live(b, &b.session.market_source()),
                    &mut self.last_grid,
                    half_rows,
                    std::mem::take(&mut self.market_dirty),
                    if reset_axis { None } else { self.band },
                );
            }
            chooser_changed |= self.model.sync_availability();
            visible && self.gate.should_notify(self.model.signature(), now as f64)
        });
        let failed = backend.read(cx).layout_save_failed;
        if chooser_changed || self.menu.read(cx).failed != failed {
            self.menu.update(cx, |menu, cx| {
                if menu.list != self.model.chooser || menu.failed != failed {
                    menu.list = self.model.chooser.clone();
                    menu.failed = failed;
                    cx.notify();
                }
            });
        }
        if header_changed {
            self.menu.update(cx, |menu, cx| {
                menu.pair.clone_from(&self.model.pair);
                menu.size = self.model.size;
                cx.notify();
            });
            self.refresh_toolbar(cx);
        }
        if reset_axis {
            self.stop_tracking(cx);
        }
        if palette_changed || style_changed || moved || notify || (reset_axis && visible) {
            cx.notify();
        }
    }

    /// Keep a picker bound to the displayed venue and coin while its menu is open.
    fn open_picker(
        &mut self,
        selected: CoreId,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(column) = self
            .model
            .columns
            .iter()
            .find(|c| c.selected.core == selected)
        else {
            return;
        };
        if column.cores.len() < 2 {
            return;
        }
        let Some(backend) = self.backend.upgrade() else {
            return;
        };
        let b = backend.read(cx);
        let items: Vec<_> = column
            .cores
            .iter()
            .filter_map(|&core| {
                let server = b.config.servers.iter().find(|server| server.id == core)?;
                if CoreAccess::of(b, &self.group, core) != column.selected.access {
                    return None;
                }
                Some((core, flatten_lines(&server.name)))
            })
            .collect();
        let panel = cx.weak_entity();
        let instrument = self.model.instrument.clone();
        let venue = column.selected.venue.clone();
        self.picker = super::picker::open(
            items,
            selected,
            event.position(),
            move |core, app| {
                let _ = panel.update(app, |this, cx| {
                    this.catalog_dirty = true;
                    this.poll(cx);
                    if core == selected
                        || this.model.instrument != instrument
                        || !this.model.columns.iter().any(|c| {
                            c.selected.venue == venue
                                && c.selected.core == selected
                                && c.cores.contains(&core)
                        })
                    {
                        return;
                    }
                    let _ = this.backend.update(cx, |b, cx| {
                        let Some(uid) = b
                            .config
                            .servers
                            .iter()
                            .find(|server| server.id == core)
                            .map(|server| server.uid)
                        else {
                            return;
                        };
                        if this.owns_settings(b) {
                            this.save_choices(
                                b,
                                cx,
                                &this.model.chooser.prefs,
                                Some((&venue, uid)),
                            );
                        } else {
                            b.layout.set_book_core(&this.group, venue.clone(), uid);
                            b.layout_dirty = true;
                        }
                    });
                    this.click.reset();
                    this.last_press = None;
                    this.catalog_dirty = true;
                    this.market_dirty = true;
                    this.poll(cx);
                    cx.notify();
                });
            },
            window,
            cx,
        );
    }

    /// Match chart gestures in screen coordinates, then re-read the destination before enqueue.
    fn press(
        &mut self,
        binding: &RowBinding,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.gate.defer_if_inactive() {
            return;
        }
        let button = match event.button {
            MouseButton::Left => TradeMouseButton::Left,
            MouseButton::Middle => TradeMouseButton::Middle,
            MouseButton::Right => TradeMouseButton::Right,
            MouseButton::Navigate(NavigationDirection::Back) => TradeMouseButton::Back,
            MouseButton::Navigate(NavigationDirection::Forward) => TradeMouseButton::Forward,
        };
        let pos = (f32::from(event.position.x), f32::from(event.position.y));
        let screen = screen_pos(window, event.position);
        self.submit(
            binding,
            pos,
            |this, b| {
                let clicks = press_count(
                    &mut this.click,
                    &mut this.last_press,
                    binding,
                    event,
                    moon_chart::paint::now_unix_ms(),
                    screen,
                    &mut b.close_marks,
                )?;
                let cfg = b.preview.as_ref().unwrap_or(&b.config);
                book_placement(&cfg.hotkeys, button, event.modifiers, clicks)
            },
            cx,
        );
    }

    /// Resolve a row again before either a placement or a fixed-book market key.
    /// Both callers sample the current chart axis before taking the backend lease.
    pub(super) fn live_target(
        &mut self,
        b: &crate::Backend,
        selected: &super::source::Source,
        current_band: Option<super::alignment::Band>,
        binding: &RowBinding,
    ) -> Option<super::adapter::OrderTarget> {
        let source = b.session.market_source();
        // Dispatch reads current facts even before their observer fires. Reconcile this
        // uncached result on the next poll even if the previous binding is now invalid.
        self.catalog_dirty = true;
        let live = self
            .catalog
            .resolve(b, &source, &self.group, selected, self.preferences(b));
        let current =
            live.current_target(b, &source, self.last_grid.as_ref(), binding, current_band);
        #[cfg(test)]
        let current = match &self.bench {
            Some(bench) => bench.current.borrow().clone(),
            None => current,
        };
        current
    }

    /// Place on a row, for a click and for a trading key alike: re-read the destination, compare
    /// it with the painted one, send, and show the result in the column.
    ///
    /// Returns:
    ///     The outcome, or `None` when the press was not an order at all.
    pub(super) fn submit(
        &mut self,
        binding: &RowBinding,
        pos: (f32, f32),
        intent: impl FnOnce(&mut Self, &mut crate::Backend) -> Option<Placement>,
        cx: &mut Context<Self>,
    ) -> Option<BookOrderSent> {
        let target = &binding.target;
        // A retained chart can pan between repaints. Read before borrowing the backend
        // for dispatch, and compare the resulting axis with the actual rendered target.
        let selected = self.source(cx);
        let current_band = self.current_band(&selected);
        let backend = self.backend.upgrade()?;
        let sent = backend.update(cx, |b, bcx| {
            if !self.installed(b)
                || self
                    .areas
                    .body
                    .window()
                    .is_some_and(|owner| crate::shell::editor::gate::is_edited(b, owner))
            {
                return None;
            }
            let intent = intent(self, b)?;
            let current = self.live_target(b, &selected, current_band, binding);
            if binding.stale_target(current.as_ref()) {
                self.click.reset();
                self.last_press = None;
                return Some(BookOrderSent {
                    placed: false,
                    refusal: Some(rust_i18n::t!("exchange_books.price_moved").to_string()),
                });
            }
            let core = target.core;
            let market = &target.market;
            let sent = match intent {
                Placement::Market { short } => {
                    let entry = binding.submit_market(
                        current.as_ref(),
                        &self.group,
                        short,
                        |target, group, side| {
                            crate::hotkeys::market_entry(b, bcx, Some(target), Some(group), side)
                        },
                    );
                    // Market entry displays its own refusal.
                    BookOrderSent {
                        placed: entry.is_some(),
                        refusal: None,
                    }
                }
                Placement::AtPrice { short, .. } => {
                    let price = binding.price(current.as_ref(), short)?;
                    #[cfg(test)]
                    if let Some(bench) = &self.bench {
                        return Some(bench.record(target, price, intent));
                    }
                    send_book_order(b, Some(&self.group), core, market, price, intent, pos)
                }
            };
            Some(sent)
        })?;
        if let Some(reason) = sent.refusal.clone() {
            crate::hotkeys::warn_in_active_window(cx, reason);
        }
        if sent.placed {
            self.click.reset();
            super::pending::Pending::record(self.backend.clone(), target, cx);
            cx.notify();
        }
        cx.stop_propagation();
        Some(sent)
    }
}

/// Match chart precedence: New Long and New Short place at the clicked book price. Other
/// bound actions consume their gesture without falling through to a placement slot.
pub(super) fn book_placement(
    hotkeys: &HotkeysConfig,
    button: TradeMouseButton,
    modifiers: Modifiers,
    clicks: usize,
) -> Option<Placement> {
    let Some(slot) = hotkeys.action_for_gesture(|binding| {
        ChartPanel::gesture_matches(binding, button, modifiers, clicks)
    }) else {
        return placement_intent(hotkeys, button, modifiers, clicks);
    };
    let short = match crate::hotkeys::action_of(slot, hotkeys) {
        crate::hotkeys::HotkeyAction::NewLong => false,
        crate::hotkeys::HotkeyAction::NewShort => true,
        _ => return None,
    };
    Some(Placement::AtPrice {
        short,
        pending: false,
    })
}

/// A window-wide second click must not extend a press on a different market or row.
/// A press left over from closing a chart or a coin list is no part of a trade.
pub(super) fn press_count(
    click: &mut ClickSeries,
    last: &mut Option<RowBinding>,
    binding: &RowBinding,
    event: &MouseDownEvent,
    now: f64,
    screen: (f32, f32),
    closed: &mut CloseMarks,
) -> Option<usize> {
    // The axis validates the current order price, but a repaint alone does not
    // change the clicked cell. Only normalize the private history copy.
    if let Some(previous) = last
        && previous.target.band != binding.target.band
    {
        std::rc::Rc::make_mut(&mut previous.target).band = binding.target.band;
    }
    if last.as_ref() != Some(binding) {
        click.reset();
        *last = Some(binding.clone());
    }
    click.count(event.button, event.click_count, now, screen, closed)
}

impl EventEmitter<PanelEvent> for ExchangeBooksPanel {}

impl Focusable for ExchangeBooksPanel {
    /// Hand focus back to this panel when the dock selects its tab.
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Panel for ExchangeBooksPanel {
    /// Revoke the retained strip's target on cover and catch up when this tab returns.
    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        crate::panels::instance::live::set_active(active, cx);
        if self.preview.is_some() {
            if active && self.preview_poll.is_none() {
                self.start_polling(cx);
            } else if !active {
                self.preview_poll = None;
                self.gate.set_active(false);
                self.gate.defer_if_inactive();
                return;
            }
        }
        self.publish_visibility(active, cx);
        if !active {
            self.menu
                .update(cx, |menu, cx| menu.close(false, window, cx));
            self.stop_tracking(cx);
        }
        if self.gate.set_active(active) {
            self.catalog_dirty = true;
            self.market_dirty = true;
            self.poll(cx);
            cx.notify();
        }
    }

    /// Keep persisted identity independent of language.
    fn panel_name(&self) -> &'static str {
        Self::NAME
    }

    /// Leave room for dock controls before the tab viewport clips the label.
    fn tab_name(&self, cx: &App) -> Option<SharedString> {
        Some(header::tab_name(self.width, cx))
    }

    /// Closing a books panel frees both subscriptions.
    fn closable(&self, _: &App) -> bool {
        true
    }

    /// Only a standalone book may move its facts from the dock title into the panel.
    fn show_dock_header(&self, cx: &App) -> bool {
        self.backend.upgrade().is_none_or(|backend| {
            let b = backend.read(cx);
            match &self.preview {
                Some(block) => block.dock_header(b),
                None => crate::panels::instance::live_header(b, &self.group, &self.name),
            }
        })
    }

    /// Localize the standalone split header.
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        panel_meta::panel_title(self.panel_name())
    }

    /// Save the owning group and the style. The picked cores live in the window layout beside the
    /// chosen exchanges, so they also survive a detach and a return; live orders are never saved.
    fn dump(&self, cx: &App) -> PanelState {
        let mut state = Self::saved_state(&self.group, *self.kind.read(cx));
        state.panel_name.clone_from(&self.name);
        state
    }

    /// Use the dock's compact native detach button and its existing guarded shell route.
    fn detachable(&self, _: &App) -> bool {
        true
    }

    /// Keep close and detach available when the dock cannot also fit zoom.
    fn zoomable(&self, cx: &App) -> bool {
        header::zoom_fits(self.width, cx)
    }

    /// The toolbar owner must repaint when its measured content changes.
    fn on_added_to(
        &mut self,
        dock_area: WeakEntity<DockArea>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        crate::panels::instance::live::attached(&self.name, &dock_area, cx);
        self.removed = false;
        self.dock = Some(dock_area);
    }

    /// Parking and closing both release the sibling plot's reserved header space.
    fn on_removed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.publish_visibility(false, cx);
        self.menu
            .update(cx, |menu, cx| menu.close(false, window, cx));
        self.stop_tracking(cx);
        self.areas.body.clear();
        self.dock = None;
        self.removed = true;
        self.poll(cx);
    }

    /// Use the standard group-panel detach action beside the style selector.
    fn toolbar_buttons(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Vec<AnyElement>> {
        let plan = Header::measure(&self.model, self.width, false, cx);
        Some(plan.toolbar(
            &self.model.pair,
            header::switch(self.style_handle(cx), self.displayed_kind(cx)),
            self.menu.clone(),
            &self.areas,
            cx,
        ))
    }
}

impl Render for ExchangeBooksPanel {
    /// Bind prices and picker gestures weakly so obsolete cells cannot keep the panel subscribed.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.areas.fixed = self
            .backend
            .upgrade()
            .is_some_and(|b| self.is_fixed(b.read(cx)));
        self.device_scale = window.scale_factor();
        self.track_plot(window, cx);
        // A look change can draw before the next market poll, including on an idle book.
        if let Some(theme) = &mut self.model.depth_theme
            && let Some(backend) = self.backend.upgrade()
        {
            theme.clone_from(
                backend
                    .read(cx)
                    .scene_appearance(Some(&self.group), window)
                    .chart_theme(),
            );
        }
        let panel = cx.weak_entity();
        let picker = panel.clone();
        let measure = panel.clone();
        let mut root = moon_ui::v_flex()
            .relative()
            .size_full()
            .min_h_0()
            .overflow_hidden();
        let detached = self.dock.is_none() && self.preview.is_none();
        if detached
            || (self.preview.is_none()
                && !self.show_dock_header(cx)
                && !crate::panels::instance::twin_label::book_in_strip(&self.group, &self.name, cx))
        {
            root = root.child(
                self.scene_header(self.width, cx)
                    .debug_selector(|| "books-local-header".into()),
            );
        }
        let width = self.width;
        let content = view::books(
            &self.model,
            (&self.scroll, width, detached),
            &self.rows,
            move |binding, event, window, cx| {
                let _ = panel.update(cx, |this, cx| this.press(binding, event, window, cx));
            },
            move |selected, event, window, cx| {
                let _ = picker.update(cx, |this, cx| this.open_picker(selected, event, window, cx));
            },
            cx.listener(|this, _, window, cx| {
                if this.model.state.offers_chooser() {
                    this.menu
                        .update(cx, |menu, cx| menu.open(false, window, cx));
                    return;
                }
                if this.model.state != super::columns::PanelState::OneCore {
                    return;
                }
                let Some(backend) = this.backend.upgrade() else {
                    return;
                };
                crate::connect_wizard::open(
                    backend,
                    Some(window.window_handle()),
                    window.display(cx).map(|display| display.id()),
                    cx,
                );
            }),
            window,
            cx,
        );
        let body = self.areas.body.clone();
        root.track_focus(&self.focus)
            .child(div().flex_1().min_h_0().w_full().child(content))
            // Last, so that no control of the panel itself hides it from the pointer.
            .child(
                canvas(
                    move |bounds, window, _| body.set(bounds, window),
                    move |bounds, _, window, _| {
                        let next = f32::from(bounds.size.width);
                        if width != next {
                            window.on_next_frame(move |_, cx| {
                                let _ = measure.update(cx, |this, cx| {
                                    this.width = next;
                                    this.refresh_toolbar(cx);
                                    cx.notify();
                                });
                            });
                        }
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
    }
}
