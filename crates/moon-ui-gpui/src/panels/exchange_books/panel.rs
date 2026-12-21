//! Dock integration, timer-driven sampling and guarded press dispatch for exchange books.

use gpui::*;
use moon_core::config::{BookKind, HotkeysConfig, Placement};
use moon_core::session::CoreId;
use moon_ui::{DockArea, DockEvent, Panel, PanelEvent, PanelState};

use super::ExchangeBooksPanel;
use super::adapter::{BookFeed, Feedback, RowBinding, known_uids};
use super::lifecycle::{OrderStatus, SentOrder};
use super::{
    header::{self, Header},
    view,
};
use crate::display_text::flatten_lines;
use crate::panels::chart::click_series::{ClickSeries, press_is_close_residue};
use crate::panels::chart::{
    BookOrderSent, ChartPanel, TradeMouseButton, placement_intent, send_book_order,
};
use crate::persistence::{dock_persist, panel_meta};

impl ExchangeBooksPanel {
    /// Stable dock key shared between the reconstructed panel and its saved group payload.
    const NAME: &'static str = "ExchangeBooks";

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
                }
            });
        }
        cx.notify();
    }

    /// Persist only the user's decision, even if it matches the active chart today.
    pub(crate) fn resolve_kind(choice: Option<BookKind>, chart: Option<BookKind>) -> BookKind {
        choice.or(chart).unwrap_or(BookKind::Ladder)
    }

    /// The view and the model must see the same effective choice after a graphics edit.
    fn effective_kind(&self, cx: &App) -> BookKind {
        let choice = *self.kind.read(cx);
        let chart = self.charts(cx).map(|tabs| tabs.read(cx).book_kind(cx));
        Self::resolve_kind(choice, chart)
    }

    /// Toolbar content is owned by the dock and is not redrawn by a panel-only notify.
    fn refresh_toolbar(&self, cx: &mut App) {
        if let Some(dock) = self.dock.as_ref().and_then(|d| d.upgrade()) {
            cx.defer(move |cx| dock.update(cx, |_, cx| cx.notify()));
        }
    }

    /// Reconcile subscriptions even while hidden. A visible book also follows any chart
    /// movement that the GPU presented without redrawing the dock.
    pub(super) fn poll(&mut self, cx: &mut Context<Self>) {
        let visible = !self.gate.defer_if_inactive();
        let moved = visible && self.sync_plot(cx);
        let half_rows = view::half_rows(&self.scroll, cx);
        let now = self.started.elapsed().as_millis() as u64;
        let Some(backend) = self.backend.upgrade() else {
            return;
        };
        let mut reset_axis = false;
        let kind = self.effective_kind(cx);
        let style_changed = visible && self.model.depth_theme.is_some() != (kind == BookKind::Bars);
        let mut header_changed = style_changed;
        let mut rebuilt = false;
        let notify = backend.update(cx, |b, _| {
            if !crate::workspace::should_persist_normal_dock(b.workspace_mode(&self.group)) {
                self.ledger.sync(b, Default::default());
                self.click.reset();
                self.last_press = None;
                self.catalog_dirty = true;
                self.market_dirty = true;
                self.model.observe(b.session.store(), &mut self.status, now);
                return false;
            }
            if self.catalog_dirty
                || b.layout
                    .book_venues
                    .as_ref()
                    .is_some_and(|p| p != &self.model.chooser.prefs)
                || self
                    .catalog
                    .target_changed(b.main_chart_target_ref(&self.group))
            {
                let source = b.session.market_source();
                let mut model = self.catalog.resolve(b, &source, &self.group, &self.picks);
                rebuilt = true;
                header_changed |= model.pair != self.model.pair || model.size != self.model.size;
                model.project(b.layout.book_venues.as_ref());
                if !model.chooser.prefs.order.is_empty()
                    && b.layout.book_venues.as_ref() != Some(&model.chooser.prefs)
                {
                    b.layout.book_venues = Some(model.chooser.prefs.clone());
                    b.layout_dirty = true;
                }
                model.retain_offline(&self.model);
                self.ledger.sync(b, model.desired());
                model.reconcile_feedback(&self.model, &mut self.status);
                if model.instrument != self.model.instrument {
                    reset_axis = true;
                    self.click.reset();
                    self.last_press = None;
                    self.last_grid = None;
                } else {
                    model.take_depth(&mut self.model);
                }
                self.model = model;
                self.catalog_dirty = false;
            }
            if visible {
                self.model
                    .apply_kind(kind, b.preview.as_ref().unwrap_or(&b.config).chart_theme());
                self.model.sample(
                    &BookFeed::live(b, &b.session.market_source()),
                    &mut self.last_grid,
                    half_rows,
                    std::mem::take(&mut self.market_dirty),
                    if reset_axis { None } else { self.band },
                );
            }
            self.model.observe(b.session.store(), &mut self.status, now);
            visible && self.gate.should_notify(self.model.signature(b), now as f64)
        });
        let failed = backend.read(cx).layout_save_failed;
        if rebuilt || self.menu.read(cx).failed != failed {
            self.menu.update(cx, |menu, cx| {
                if menu.list != self.model.chooser || menu.failed != failed {
                    menu.list = self.model.chooser.clone();
                    menu.failed = failed;
                    cx.notify();
                }
            });
        }
        if header_changed {
            let header = Header::measure(&self.model, self.width, self.dock.is_none(), cx);
            self.menu.update(cx, |menu, cx| {
                menu.tip = header.tip;
                cx.notify();
            });
            self.refresh_toolbar(cx);
        }
        if reset_axis {
            self.stop_tracking(cx);
        }
        if style_changed || moved || notify || (reset_axis && visible) {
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
        if column.cores.len() < 2 || column.feedback.locked() {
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
                if !b.workspace_action_allows_core(Some(&self.group), core) {
                    return None;
                }
                Some((core, flatten_lines(&server.name)))
            })
            .collect();
        let panel = cx.weak_entity();
        let instrument = self.model.instrument.clone();
        let venue = column.selected.venue.clone();
        super::picker::open(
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
                                && !c.feedback.locked()
                                && c.cores.contains(&core)
                        })
                    {
                        return;
                    }
                    this.picks.insert(venue.clone(), core);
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
        let origin = window.bounds().origin;
        let zoom = window.content_zoom();
        let pos = (f32::from(event.position.x), f32::from(event.position.y));
        let screen = (
            f32::from(origin.x) + pos.0 * zoom,
            f32::from(origin.y) + pos.1 * zoom,
        );
        let target = &binding.target;
        // A retained chart can pan between repaints. Read before borrowing the backend
        // for dispatch, and compare the resulting axis with the actual rendered target.
        let current_band = target.band.and_then(|_| self.current_band(cx));
        let Some(backend) = self.backend.upgrade() else {
            return;
        };
        let Some(BookOrderSent {
            placed,
            quote_refusal,
        }) = backend.update(cx, |b, bcx| {
            if !crate::workspace::should_persist_normal_dock(b.workspace_mode(&self.group))
                || self
                    .status
                    .get(&target.venue)
                    .is_some_and(OrderStatus::is_locked)
            {
                return None;
            }
            let clicks = press_count(
                &mut self.click,
                &mut self.last_press,
                binding,
                event,
                moon_chart::paint::now_unix_ms(),
                screen,
                &mut b.last_chart_close,
            )?;
            let cfg = b.preview.as_ref().unwrap_or(&b.config);
            let intent = book_placement(&cfg.hotkeys, button, event.modifiers, clicks)?;
            let source = b.session.market_source();
            // Dispatch reads current facts even before their observer fires. Reconcile this
            // uncached result on the next poll even if the previous binding is now invalid.
            self.catalog_dirty = true;
            let live = self.catalog.resolve(b, &source, &self.group, &self.picks);
            let band = match intent {
                Placement::AtPrice { .. } => current_band,
                Placement::Market { .. } => target.band,
            };
            let current = live.current_target(b, &source, self.last_grid.as_ref(), binding, band);
            let core = target.core;
            let market = &target.market;
            let known = known_uids(b.session.store().core(core)?, market);
            let (short, pending, price, sent) = match intent {
                Placement::Market { short } => {
                    let Some(price) = binding.submit_market(
                        current.as_ref(),
                        &self.group,
                        short,
                        |target, group, side| {
                            crate::hotkeys::market_entry(b, bcx, Some(target), Some(group), side)
                        },
                    ) else {
                        // Market entry already displays its own refusal. Do not start a lock.
                        return Some(BookOrderSent::default());
                    };
                    let sent = BookOrderSent {
                        placed: true,
                        quote_refusal: None,
                    };
                    (short, false, price, sent)
                }
                Placement::AtPrice { short, pending } => {
                    let price = binding.price(current.as_ref(), short)?;
                    let sent =
                        send_book_order(b, Some(&self.group), core, market, price, intent, pos);
                    (short, pending, price, sent)
                }
            };
            if sent.placed {
                self.status.entry(target.venue.clone()).or_default().begin(
                    binding.price_ticks,
                    SentOrder {
                        side_short: short,
                        pending,
                        price,
                        col_tick: target.col_tick,
                        grid_tick: target.grid_tick,
                    },
                    self.started.elapsed().as_millis() as u64,
                    known,
                );
            }
            Some(sent)
        })
        else {
            return;
        };
        if let Some(reason) = quote_refusal {
            crate::hotkeys::warn_in_active_window(cx, reason);
        }
        if placed {
            self.click.reset();
            if let Some(column) = self
                .model
                .columns
                .iter_mut()
                .find(|c| c.selected.venue == target.venue)
            {
                column.feedback = Feedback::Placing(binding.price_ticks);
            }
            cx.notify();
        }
        cx.stop_propagation();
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
/// Track a drifting close gesture's position without extending the original deadline.
pub(super) fn press_count(
    click: &mut ClickSeries,
    last: &mut Option<RowBinding>,
    binding: &RowBinding,
    event: &MouseDownEvent,
    now: f64,
    screen: (f32, f32),
    closed: &mut Option<(f64, (f32, f32))>,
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
    let count = click.observe(event.button, event.click_count, now, screen);
    if press_is_close_residue(*closed, now, screen) {
        if let Some((_, pos)) = closed {
            *pos = screen;
        }
        return None;
    }
    Some(count)
}

impl EventEmitter<PanelEvent> for ExchangeBooksPanel {}

impl Focusable for ExchangeBooksPanel {
    /// Hand focus back to this panel when the dock selects its tab.
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Panel for ExchangeBooksPanel {
    /// A hidden tab owes one fresh snapshot on return.
    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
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

    /// Use the same localized label on the tab and detached window.
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        panel_meta::tab_label(self.panel_name())
    }

    /// Closing a books panel frees both subscriptions.
    fn closable(&self, _: &App) -> bool {
        true
    }

    /// A split with one panel still needs the close and detach actions.
    fn show_dock_header(&self, _: &App) -> bool {
        true
    }

    /// Localize the standalone split header.
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        panel_meta::panel_title(self.panel_name())
    }

    /// Save the owning group without serializing runtime picks or live orders.
    fn dump(&self, cx: &App) -> PanelState {
        Self::saved_state(&self.group, *self.kind.read(cx))
    }

    /// The shared detach control uses this handle to remove its source tab.
    fn on_added_to(
        &mut self,
        dock_area: WeakEntity<DockArea>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.dock = Some(dock_area);
    }

    /// Parking and closing both release the sibling plot's reserved header space.
    fn on_removed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu
            .update(cx, |menu, cx| menu.close(false, window, cx));
        self.stop_tracking(cx);
        self.dock = None;
    }

    /// Use the standard group-panel detach action beside the style selector.
    fn toolbar_buttons(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Vec<AnyElement>> {
        let mut items = Vec::new();
        let header = Header::measure(&self.model, self.width, false, cx);
        if header.pair {
            items.push(header.facts(&self.model.pair, false, cx).into_any_element());
        }
        if !header.below {
            items.push(
                header::switch(&self.kind, self.effective_kind(cx), header.switch_width, cx)
                    .into_any_element(),
            );
        }
        items.push(self.menu.clone().into_any_element());
        items.push(crate::panels::detach_button(
            self.panel_name(),
            self.group.clone(),
            self.backend.upgrade()?,
            self.dock.clone(),
            cx,
        ));
        Some(items)
    }
}

impl Render for ExchangeBooksPanel {
    /// Bind prices and picker gestures weakly so obsolete cells cannot keep the panel subscribed.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.track_plot(window, cx);
        let panel = cx.weak_entity();
        let picker = panel.clone();
        let measure = panel.clone();
        let mut root = moon_ui::v_flex()
            .relative()
            .size_full()
            .min_h_0()
            .overflow_hidden();
        let detached = self.dock.is_none();
        let header = Header::measure(&self.model, self.width, detached, cx);
        let selector =
            || header::switch(&self.kind, self.effective_kind(cx), header.switch_width, cx);
        if detached {
            root = root.child(header.line(
                &self.model.pair,
                selector(),
                Some(self.menu.clone().into_any_element()),
                cx,
            ));
        }
        if header.below {
            root = root.child(header.line(&self.model.pair, selector(), None, cx));
        }
        let width = self.width;
        let content = view::books(
            &self.model,
            (&self.scroll, width, detached),
            move |binding, event, window, cx| {
                let _ = panel.update(cx, |this, cx| this.press(binding, event, window, cx));
            },
            move |selected, event, window, cx| {
                let _ = picker.update(cx, |this, cx| this.open_picker(selected, event, window, cx));
            },
            cx.listener(|this, _, window, cx| {
                if this.model.state == super::columns::PanelState::AllOff {
                    this.menu
                        .update(cx, |menu, cx| menu.open(false, window, cx));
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
        root.track_focus(&self.focus)
            .child(div().flex_1().min_h_0().w_full().child(content))
            .child(
                canvas(
                    |_, _, _| (),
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
