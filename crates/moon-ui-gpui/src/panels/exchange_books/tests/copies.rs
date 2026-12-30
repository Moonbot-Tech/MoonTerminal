//! End-to-end probes used by the real preset and dock tests.

use super::super::ExchangeBooksPanel;
use super::{Host, Probe, bounds, draw};
use gpui::{App, AppContext, Context, VisualTestContext, px, size};
use moon_core::config::{Placement, UiThemeMode};

impl ExchangeBooksPanel {
    /// Keep probes in the same clock bucket, with the repaint floor already elapsed.
    /// A pending grid change must reach the warm-up poll, never the colour-only one.
    /// A covered book would turn the no-notification assertion into a false positive.
    pub(crate) fn poll_depth_color(&mut self, cx: &mut Context<Self>) -> [u8; 3] {
        assert!(self.gate.is_active());
        self.started = std::time::Instant::now();
        crate::panels::common::tests::elapse_floor(&mut self.gate);
        self.poll(cx);
        self.model.depth_theme.as_ref().expect("visible bars").bg
    }

    /// Read the best bid from the rendered grid without polling or waking a covered book.
    pub(crate) fn bid_ticks(&self, core: u64) -> Option<i64> {
        self.model
            .visible()
            .find(|c| c.selected.core == core)?
            .rows
            .iter()
            .filter(|row| row.bid_value > 0.)
            .map(|row| row.price_ticks)
            .max()
    }

    /// Resolve builds a new chooser while the old nonempty vector is still owned by the model.
    pub(crate) fn poll_chooser(&mut self, cx: &mut Context<Self>) -> usize {
        self.poll(cx);
        assert!(!self.model.chooser.rows.is_empty());
        self.model.chooser.rows.as_ptr() as usize
    }

    /// Use the same handle the style button observes, then the venue picker's write path.
    pub(crate) fn edit_copy(&self, cx: &mut Context<Self>) {
        Self::select_kind(
            &self.block_kind,
            Some(moon_core::config::BookKind::Ladder),
            cx,
        );
        let mut prefs = self.model.chooser.prefs.clone();
        prefs.order.reverse();
        let venue = self
            .model
            .visible()
            .find(|c| c.selected.core == 3)
            .expect("visible venue")
            .selected
            .venue
            .clone();
        prefs.off.push(venue.clone());
        self.backend
            .update(cx, |b, c| {
                self.save_choices(b, c, &prefs, Some((&venue, 3)));
            })
            .unwrap();
    }

    /// Identify the first visible book by its painted position, independent of construction order.
    pub(crate) fn painted_left(&self) -> Option<f32> {
        let bounds = self.areas.body.bounds();
        (!bounds.is_empty() && self.dock.is_some() && self.gate.is_active())
            .then(|| bounds.left().into())
    }

    /// Sample through the production timer body, including market and eligibility resolution.
    pub(crate) fn probe_book(
        &mut self,
        cx: &mut Context<Self>,
    ) -> (Option<(u64, String)>, bool, bool) {
        self.catalog_dirty = true;
        self.poll(cx);
        let target = self
            .model
            .instrument
            .as_ref()
            .map(|i| (i.chart.core, i.market.clone()));
        (
            target,
            self.model.visible().any(|c| c.queued.is_some()),
            self.band.is_some(),
        )
    }

    /// Hold a real row across a layout change and invoke the same check as mouse and keyboard.
    pub(crate) fn painted_buy(
        &self,
        core: u64,
    ) -> impl Fn(&mut Self, &mut Context<Self>) -> bool + use<> {
        let column = self
            .model
            .visible()
            .find(|c| c.selected.core == core)
            .unwrap_or_else(|| {
                panic!(
                    "no column for {core}: {:?}, {:?}",
                    self.model.state, self.model.instrument
                )
            });
        let binding = column
            .rows
            .iter()
            .find(|r| r.buy)
            .and_then(|row| column.bind(row))
            .unwrap_or_else(|| {
                panic!(
                    "no live row for {core}: {:?}, {:?}",
                    column.state(),
                    self.model.grid
                )
            });
        move |panel, cx| {
            panel
                .submit(
                    &binding,
                    (0., 0.),
                    |_, _| {
                        Some(Placement::AtPrice {
                            short: false,
                            pending: false,
                        })
                    },
                    cx,
                )
                .is_some_and(|sent| sent.placed)
        }
    }

    /// Compare the applied style and live chooser, separately from the journal.
    pub(crate) fn projected_book(&self) -> (bool, Vec<String>) {
        (
            self.model.depth_theme.is_some(),
            self.model
                .chooser
                .prefs
                .order
                .iter()
                .map(|k| k.exchange.clone())
                .collect(),
        )
    }

    /// Keep a press on a different coin independent of a mark on this core.
    pub(crate) fn queued_mark(&self) -> bool {
        self.model.visible().any(|c| c.queued.is_some())
    }

    /// Check the table created for a named copy, including the detached width context.
    pub(crate) fn check_orders(panel: &crate::panels::OrdersPanel, cx: &App, width: f32) {
        assert_eq!(panel.sel_cores, std::collections::HashSet::from([2]));
        let table = panel.table_state();
        let state = table.read(cx);
        assert_eq!(state.column_widths["size"], width);
        let keys: Vec<&str> = state
            .column_order
            .iter()
            .take(2)
            .map(|key| key.as_ref())
            .collect();
        assert_eq!(keys, ["core", "size"]);
    }

    /// A book missing from an AUTO dock must release its market leases.
    pub(crate) fn has_subscriptions(&self) -> bool {
        self.ledger.has_subscriptions()
    }
}

/// A dock at its actual minimum must keep both actions and any displayed amount intact.
#[gpui::test]
fn minimum_header_keeps_complete_amount_and_controls(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    let minimum = crate::persistence::panel_meta::min_extent("ExchangeBooks");
    for zoom in [1., 2.] {
        cx.update(|app| {
            moon_ui::MoonTheme::install_config(
                crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, zoom),
                app,
            )
        });
        for locale in ["en", "ru", "es", "uk", "tr", "pt", "vi", "zh"] {
            let _locale = crate::test_locale::force(locale);
            for width in [minimum, 720.] {
                let win = cx.open_window(size(px(width), px(480.)), |_, app| {
                    Host(app.new(|cx| {
                        let mut probe =
                            Probe::with_controls(width - 2., false, UiThemeMode::Light, cx);
                        probe.books.size = Some(250.);
                        probe
                    }))
                });
                let visual = &mut VisualTestContext::from_window(win.into(), cx);
                draw(visual);
                let switch = bounds(visual, "books-switch");
                let gear = bounds(visual, "book-gear");
                assert!(
                    switch.left() >= px(0.)
                        && switch.right() <= gear.left()
                        && gear.right() <= px(width),
                    "{locale} {zoom} {width} {switch:?} {gear:?}"
                );
                if let Some(amount) = visual.debug_bounds("books-order-size") {
                    let size = visual.update(|_, cx| amount_width(cx));
                    assert!(
                        amount.size.width >= px(size) && amount.right() <= switch.left(),
                        "{locale} {zoom} {width} {amount:?}"
                    );
                } else {
                    assert_eq!(width, minimum, "{locale} {zoom}");
                }
                visual.update(|window, _| window.remove_window());
            }
        }
    }
}

/// The complete localized number alone sets a lower bound independent of toolbar budgeting.
fn amount_width(cx: &App) -> f32 {
    crate::design::ui_text_width_zoomed(cx, "250", crate::design::BODY_TEXT - 4., 400., true)
}

impl ExchangeBooksPanel {
    /// Exercise the actual row callback without requiring a network screener snapshot.
    pub(crate) fn route_coin(
        b: &mut crate::Backend,
        group: &str,
        target: (u64, String),
        cx: &mut Context<crate::Backend>,
    ) -> bool {
        crate::panels::coins::route_click(b, group, target, || cx.notify())
    }

    /// Locate a certified bid on the painted grid and the venue header directly above it.
    pub(crate) fn bid_and_header(&self, core: u64, scale: f32) -> [gpui::Point<gpui::Pixels>; 2] {
        let index = self
            .model
            .visible()
            .position(|col| col.selected.core == core)
            .expect("visible venue");
        let column = self.scroll.bounds_for_item(index).expect("drawn venue");
        let x = column.center().x + self.scroll.offset().x;
        let head = gpui::point(x, column.top() + px(8.));
        assert!(self.rows.at(head, scale).is_none());
        let bid = (0..f32::from(column.size.height) as usize)
            .find_map(|offset| {
                let at = gpui::point(x, column.top() + px(offset as f32));
                let row = self.rows.at(at, scale)?;
                let price = row.price(Some(&row.target), false)?;
                (row.target.core == core && price <= 99.).then_some(at)
            })
            .unwrap_or_else(|| {
                panic!(
                    "no certified bid on {core}: {column:?}, {:?}",
                    self.model.grid
                )
            });
        [bid, head]
    }

    /// The headless platform needs an explicit hover to exercise the normal key priority.
    pub(crate) fn press_over_book(
        backend: &gpui::Entity<crate::Backend>,
        group: &str,
        w: &gpui::Window,
        cx: &mut App,
    ) {
        use super::super::pointer::HOVERED;
        HOVERED.set(Some(w.window_handle().window_id()));
        let target = backend.read(cx).window_target(group);
        assert!(crate::hotkeys::new_long(
            backend, false, target, group, w, cx
        ));
        HOVERED.set(None);
    }
}
