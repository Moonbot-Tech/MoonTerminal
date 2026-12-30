//! Real gear copies in a narrow Detects dock, including the placements folded into More.

use std::cell::RefCell;

use gpui::{
    AppContext as _, Bounds, Context, Div, Entity, InteractiveElement as _, IntoElement, Modifiers,
    ParentElement as _, Pixels, Render, Styled as _, VisualTestContext, Window, div, px, size,
};
use moon_core::config::{Language, UiThemeMode, presets::sections::bars};
use moon_ui::Root;

use super::super::DetectsPanel;
use crate::{
    Backend,
    panels::common::tests::instance,
    persistence::panel_meta::min_extent,
    shell::presets::tests::terminal::Terminal,
    test_support::fixtures,
    window::group_window::{GROUP_WINDOW_MIN_H, GROUP_WINDOW_MIN_W},
};

const GROUP: &str = "UNIT_01";
const COPY: &str = "Detects~abcd";
const COPIES: usize = 10;
const POPUP: &str = "detects-view-popover:Detects~abcd:popup";

thread_local! {
    /// Capture only the current test's next frame, without adding wrappers around the controls.
    static CHILDREN: RefCell<Option<Vec<Bounds<Pixels>>>> = const { RefCell::new(None) };
}

/// Observe the actual gear and More bounds while leaving the golden recorder in place.
pub(in crate::panels::detects) fn observe(band: Div) -> Div {
    if CHILDREN.with_borrow(Option::is_none) {
        return band;
    }
    band.on_children_prepainted(|bounds, _, _| CHILDREN.set(Some(bounds)))
}

/// Keep the feed at its dock minimum even when the window has room for a settings popup.
struct Dock(Entity<DetectsPanel>);

impl Render for Dock {
    /// Give the feed an actual clip so a trigger beyond the edge cannot respond to a press.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| "gear-slot".into())
            .w(px(min_extent("Detects")))
            .h_full()
            .overflow_hidden()
            .child(self.0.clone())
    }
}

/// Force the same number of frames after clicks and after a dock membership change.
pub(super) fn paint(v: &mut VisualTestContext) {
    for _ in 0..3 {
        v.run_until_parked();
        v.update(|w, cx| {
            w.refresh();
            let _ = w.draw(cx);
        });
    }
}

/// Install real individual placements. No other row has a gear.
fn install(backend: &Entity<Backend>, v: &mut VisualTestContext, count: usize) {
    let mut rows = serde_json::to_value(bars::derive(&|_| false, 1, 0)).unwrap();
    let places = rows["detects"].as_array_mut().unwrap();
    for index in 0..count {
        places.push(serde_json::json!({
            "kind": "control",
            "key": bars::controls::DETECTS_GEAR,
            "place": format!("detects.detects_gear~{index:04}"),
        }));
    }
    let saved = serde_json::from_value(rows).expect("valid repeated gears");
    backend.update(v, |b, cx| {
        assert!(b.install_bars(GROUP, b.workspace_mode(GROUP).into(), Some(saved), cx));
    });
    paint(v);
}

/// Compare all actual hit rectangles with the clipped dock, independently of the fit calculation.
fn more(v: &mut VisualTestContext) -> Bounds<Pixels> {
    CHILDREN.set(Some(Vec::new()));
    paint(v);
    let slot = v.debug_bounds("gear-slot").expect("dock");
    assert_eq!(slot.size.width, px(min_extent("Detects")));
    let mut hits = CHILDREN.take().unwrap();
    // The full-width measurement canvas is the only non-interactive sibling.
    if hits
        .first()
        .is_some_and(|b| b.size.width > slot.size.width / 2.)
    {
        hits.remove(0);
    }
    assert!(
        (2..COPIES).contains(&hits.len()),
        "expected visible gears and a folded tail, got {hits:?}"
    );
    let mut edge = slot.left();
    for hit in &hits {
        assert!(
            hit.left() >= edge && hit.right() <= slot.right(),
            "{hits:?} in {slot:?}"
        );
        assert!(
            hit.size.height > px(0.) && hit.size.width >= hit.size.height - px(1.),
            "clipped icon {hit:?}"
        );
        edge = hit.right();
    }
    *hits.last().unwrap()
}

/// The final visible hit must open the folded suffix, whose own first gear must still resolve
/// this feed. Removing and restoring the row must close both popups.
#[test]
fn narrow_detects_row_keeps_its_folded_gears_live() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::narrow_detects_row_keeps_its_folded_gears_live"
        ),
        || {
            fixtures::on_visual_stack(|| {
                let _locale = crate::test_locale::force("en");
                let mut app = Terminal::app();
                let backend = app.update(|cx| fixtures::backend_with_cores(1, cx));
                let handle = app.open_window(
                    size(px(GROUP_WINDOW_MIN_W), px(GROUP_WINDOW_MIN_H)),
                    |w, cx| {
                        let feed = cx.new(|cx| {
                            DetectsPanel::for_block(
                                backend.clone(),
                                instance(COPY),
                                w.window_handle(),
                                false,
                                cx,
                            )
                        });
                        let dock = cx.new(|_| Dock(feed));
                        Root::new(dock, w, cx)
                    },
                );
                let mut v = VisualTestContext::from_window(handle.into(), &app);
                for zoom in [1., 2.] {
                    v.update(|w, cx| {
                        moon_ui::MoonTheme::install_config(
                            crate::startup::moon_theme_config_for_presentation(
                                UiThemeMode::Light,
                                zoom,
                            ),
                            cx,
                        );
                        w.set_content_zoom(zoom, cx);
                    });
                    install(&backend, &mut v, COPIES);
                    assert!(v.debug_bounds("placed-controls").is_none());
                    assert!(v.debug_bounds(POPUP).is_none());
                    for language in Language::ALL {
                        rust_i18n::set_locale(language.code());
                        let hit = more(&mut v);
                        v.simulate_click(hit.center().map(|p| p * zoom), Modifiers::none());
                        paint(&mut v);
                        let menu = v.debug_bounds("placed-controls").expect("open tail");
                        let first = v.debug_bounds("overflow-slot-0").expect("folded gear");
                        assert!(menu.contains(&first.center()));
                        assert!(
                            menu.left() >= px(0.)
                                && menu.right() <= v.update(|w, _| w.viewport_size().width)
                        );
                        v.simulate_click(hit.center().map(|p| p * zoom), Modifiers::none());
                        paint(&mut v);
                        assert!(v.debug_bounds("placed-controls").is_none());
                    }
                    let hit = more(&mut v);
                    v.simulate_click(hit.center().map(|p| p * zoom), Modifiers::none());
                    paint(&mut v);
                    let gear = v.debug_bounds("overflow-slot-0").expect("folded gear");
                    v.simulate_click(gear.center().map(|p| p * zoom), Modifiers::none());
                    paint(&mut v);
                    assert!(v.debug_bounds(POPUP).is_some());
                    install(&backend, &mut v, 0);
                    assert!(v.debug_bounds("detects-gear-band").is_none());
                    assert!(v.debug_bounds("placed-controls").is_none());
                    assert!(v.debug_bounds(POPUP).is_none());
                }
            });
        },
    );
}
