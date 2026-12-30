//! Compare the actual row paints of the four panel families with the same bare table.

use std::cell::{Cell, RefCell};

use gpui::{
    AppContext, Bounds, Pixels, ScrollDelta, ScrollWheelEvent, Styled, VisualTestContext, canvas,
    point, px,
};
use moon_core::config::{
    UiThemeMode,
    presets::{DockEngine, PresetId},
};
use moon_ui::{MoonDataRow, MoonSkin, MoonTheme};

use crate::{
    design,
    panels::{
        AssetsView, CoinsPanel, OrdersPanel, ReportPanel,
        common::tests::{PanelTest, instance, with_panel},
    },
    shell::editor::gate,
    test_support::fixtures,
};

/// A painted row retains its original extent and the clipping mask in force at paint.
#[derive(Debug, Default, PartialEq)]
struct Paint {
    rows: Vec<(usize, Bounds<Pixels>, Bounds<Pixels>)>,
    fade: Option<Bounds<Pixels>>,
}

thread_local! {
    static BARE: Cell<bool> = const { Cell::new(false) };
    static PAINT: RefCell<Option<Paint>> = const { RefCell::new(None) };
}

/// Bypass all decoration for a reference frame with the same scroll handle.
pub(in crate::panels::common::whole_rows) fn bare() -> bool {
    BARE.get()
}

/// Record only quads actually submitted during the measured frame.
pub(in crate::panels::common::whole_rows) fn record_fade(strip: Bounds<Pixels>) {
    PAINT.with_borrow_mut(|paint| {
        if let Some(paint) = paint {
            assert!(paint.fade.replace(strip).is_none());
        }
    });
}

/// MoonUI lays out the banner over the cells. Measuring or constructing a row never paints it.
pub(in crate::panels) fn observe(index: usize, row: MoonDataRow) -> MoonDataRow {
    if !PAINT.with_borrow(Option::is_some) {
        return row;
    }
    row.banner(
        canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                let mask = w.content_mask().bounds;
                if !bounds.intersect(&mask).is_empty() {
                    PAINT.with_borrow_mut(|paint| {
                        paint.as_mut().unwrap().rows.push((index, bounds, mask));
                    });
                }
            },
        )
        .size_full(),
    )
}

/// Retain the actual panel and scroll position across preset changes and resizes.
struct Table {
    visual: VisualTestContext,
    chrome: f32,
    head: f32,
    row: f32,
    track: f32,
}

impl Table {
    /// Mount through the detached registry or, for Assets, its table-only dock constructor.
    fn mount(t: &mut PanelTest, name: &str, scale: f32) -> Self {
        t.set_height(425.);
        t.step(|_, w, c| w.set_content_zoom(scale, c));
        let mut visual = match name {
            "Report" | "Report~copy" => {
                let panel = t.detached::<ReportPanel>(name);
                panel.update(&mut t.app, |p, c| p.publish_wide_rows(12, c));
                t.draw_panel(panel)
            }
            "Orders" | "Orders~copy" => {
                let panel = t.detached::<OrdersPanel>(name);
                t.draw_panel(panel)
            }
            "Assets" | "Assets~copy" => {
                let panel = t.step(|b, w, c| {
                    c.new(|c| AssetsView::restored_group(b.clone(), "UNIT_01".into(), w, c))
                });
                panel.update(&mut t.app, |p, c| p.set_block(instance(name), c));
                t.draw_panel(panel)
            }
            "Coins" | "Coins~copy" => {
                let panel = t.detached::<CoinsPanel>(name);
                panel.update(&mut t.app, |p, c| p.publish_viewport_coins(12, c));
                t.draw_panel(panel)
            }
            _ => panic!("missing panel fixture for {name}"),
        };
        visual.simulate_resize(gpui::size(px(920. * scale), px(1200. * scale)));
        let (head, row, track) = visual.update(|w, c| {
            w.refresh();
            let _ = w.draw(c);
            assert_eq!(w.content_zoom(), scale);
            let track = if name.starts_with("Report") {
                design::ui_value(c, moon_ui::MOON_SCROLLBAR_TRACK)
            } else {
                0.
            };
            (design::table_head_h(c), design::table_row_h(c), track)
        });
        let slot = visual.debug_bounds("table-slot").expect("table slot");
        let chrome = 425. - f32::from(slot.size.height);
        Self {
            visual,
            chrome,
            head,
            row,
            track,
        }
    }

    /// Read the exact result of one frame, including the mask applied above a real track.
    fn draw(&mut self, reference: bool) -> (Bounds<Pixels>, Paint) {
        let paint = self.visual.update(|w, c| {
            w.refresh();
            BARE.set(reference);
            PAINT.set(Some(Paint::default()));
            let _ = w.draw(c);
            BARE.set(false);
            PAINT.take().unwrap()
        });
        assert!(!paint.rows.is_empty(), "expected live table rows");
        (self.visual.debug_bounds("table-slot").unwrap(), paint)
    }

    /// A mark may add one quad. It cannot change a single painted row or its clip.
    fn compare(&mut self, marked: bool) -> (Bounds<Pixels>, Paint) {
        let (slot, reference) = self.draw(true);
        let (actual, mut paint) = self.draw(false);
        assert_eq!(actual, slot);
        let strip = paint.fade.take();
        assert_eq!(paint, reference);
        let &(_, last, clip) = paint.rows.last().unwrap();
        let bottom = slot.bottom() - px(self.track);
        assert!(clip.bottom() <= bottom);
        let partial = last.bottom() - bottom > px(2.);
        let expected =
            Bounds::from_corners(point(slot.left(), last.top()), point(slot.right(), bottom));
        assert_eq!(strip, (marked && partial).then_some(expected));
        (slot, paint)
    }

    /// A wheel event over the incomplete row must still reach MoonUI's list.
    fn wheel(&mut self, delta: f32) {
        let slot = self.visual.debug_bounds("table-slot").unwrap();
        let zoom = self.visual.update(|w, _| w.content_zoom());
        self.visual.simulate_event(ScrollWheelEvent {
            position: point(slot.center().x, slot.bottom() - px(self.track + 2.)) * zoom,
            delta: ScrollDelta::Pixels(point(px(0.), px(delta * zoom))),
            ..Default::default()
        });
    }

    /// Show the full result, then clip row five at both sides of the two-pixel boundary.
    fn exercise(&mut self, t: &mut PanelTest) {
        let fixed = self.chrome + self.head + self.track;
        switch(t, true);
        t.set_height(fixed + self.row * 26. - 4.);
        let (slot, all) = self.compare(true);
        let &(last, row, _) = all.rows.last().unwrap();
        assert!(
            last >= 6 && row.bottom() < slot.bottom() - px(self.track),
            "{last}"
        );
        for marked in [false, true] {
            switch(t, marked);
            for missing in [1., 2., 3., self.row - 1., 14.] {
                t.set_height(fixed + self.row * 5. - missing);
                let (slot, paint) = self.compare(marked);
                assert_eq!(paint.rows.len(), 5);
                let (index, row, clip) = paint.rows[4];
                assert_eq!(index, 4);
                assert_eq!(row.top(), paint.rows[3].1.bottom());
                assert_eq!(clip.bottom(), slot.bottom() - px(self.track));
                assert_eq!(row.bottom() - clip.bottom(), px(missing));
            }
        }
        self.wheel(-self.row - 4.);
        let (slot, middle) = self.compare(true);
        assert_eq!(middle.rows[0].0, 1);
        assert_eq!(middle.rows[0].1.top(), slot.top() + px(self.head - 4.));
        for marked in [false, true, false] {
            switch(t, marked);
            assert_eq!(self.compare(marked).1, middle);
        }
        self.visual
            .update(|w, c| gate::begin(&t.backend, w, c, None));
        assert_eq!(self.compare(true).1, middle);
        self.visual.update(|w, c| gate::end(&t.backend, w, c));
        assert_eq!(self.compare(false).1, middle);
        switch(t, true);
        self.wheel(-10000.);
        let (slot, end) = self.compare(true);
        let &(index, row, clip) = end.rows.last().unwrap();
        assert_eq!(index, last);
        assert_eq!(row.bottom(), slot.bottom() - px(self.track));
        assert_eq!(row.intersect(&clip).size.height, px(self.row));
        switch(t, false);
        assert_eq!(self.compare(false).1, end);
    }
}

/// Publish a live preset change without replacing the panel that reads the mark.
fn switch(t: &mut PanelTest, marked: bool) {
    t.backend.update(&mut t.app, |b, c| {
        let group = b.presets.group_mut("UNIT_01");
        group.active_manual = if marked {
            PresetId::user("fixture")
        } else {
            PresetId::builtin("classic")
        };
        group.live_manual.engine = marked.then_some(DockEngine::Editor);
        c.notify();
    });
}

/// Exercise both identities and zoom extremes with live theme and feed sources.
fn check(t: &mut PanelTest, names: [&str; 2]) {
    t.backend.update(&mut t.app, |b, _| {
        *b.session.store_mut() = fixtures::core_store(3, 0, 24, 24, 0);
        b.initialize_main_chart_target("UNIT_01", Some((1, "XALPHAUSDT".into())));
    });
    for (mode, skin) in [
        (UiThemeMode::Light, MoonSkin::Flat),
        (UiThemeMode::Dark, MoonSkin::Flat),
        (UiThemeMode::Obsidian, MoonSkin::Facet),
    ] {
        for zoom in [1., 2.] {
            t.app.update(|c| {
                let mut config = crate::startup::moon_theme_config_for_presentation(mode, zoom);
                config.light.skin = skin;
                config.dark.skin = skin;
                MoonTheme::install_config(config, c);
            });
            for name in names {
                Table::mount(t, name, zoom).exercise(t);
            }
        }
    }
}

/// Orders owns its handle before the host is constructed.
#[test]
fn orders_viewport() {
    with_panel(concat!(module_path!(), "::orders_viewport"), |t| {
        check(t, ["Orders", "Orders~copy"])
    });
}

/// A wide report reserves the horizontal track precisely once.
#[test]
fn report_viewport() {
    with_panel(concat!(module_path!(), "::report_viewport"), |t| {
        check(t, ["Report", "Report~copy"])
    });
}

/// Assets uses the window-local fallback handle.
#[test]
fn assets_viewport() {
    with_panel(concat!(module_path!(), "::assets_viewport"), |t| {
        check(t, ["Assets", "Assets~copy"])
    });
}

/// Coins retains the same scroll position while the layout mark changes.
#[test]
fn coins_viewport() {
    with_panel(concat!(module_path!(), "::coins_viewport"), |t| {
        check(t, ["Coins", "Coins~copy"])
    });
}
