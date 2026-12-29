//! Fractional viewport heights and whole footer items at both supported zoom extremes.

use super::{figure, fitted_height, host};
use gpui::{Context, IntoElement, ParentElement, Render, Styled, Window, div, px};
use moon_ui::{MoonDataRow, MoonDataTable, MoonPalette};

/// Rounding up would leave a clipped last row above the footer.
#[test]
fn fits_every_complete_row_and_keeps_a_minimum() {
    for zoom in [1.0, 2.0] {
        let row = 23.0 * zoom;
        let head = 21.0 * zoom;
        for height in (112..=400).step_by(7) {
            let available = height as f32 * zoom;
            let fit = fitted_height(available, head, row);
            assert_eq!((fit - head) % row, 0.0);
            assert!(fit <= available && fit + row > available);
        }
        assert_eq!(fitted_height(head, head, row), head + row);
    }
}

/// A real flex layout exercises both the row host and the clip used by each figure.
struct Probe;

impl Render for Probe {
    /// Give the host a fractional last row and the footer a clipped second fact.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui::InteractiveElement;
        let table = MoonDataTable::new("probe-table", 0, |_, _, _| MoonDataRow::new([]));
        moon_ui::v_flex()
            .size_full()
            .child(host(
                "probe-host",
                false,
                "",
                MoonPalette::active(cx),
                cx,
                &crate::panels::common::tests::instance("Orders~ab12"),
                table,
            ))
            .child(
                moon_ui::h_flex()
                    .w_full()
                    .h(px(20.))
                    .flex_none()
                    .overflow_hidden()
                    .child(figure(
                        div()
                            .flex_none()
                            .w(px(150.))
                            .h_full()
                            .debug_selector(|| "first".into()),
                    ))
                    .child(figure(
                        div()
                            .flex_none()
                            .w(px(120.))
                            .h_full()
                            .debug_selector(|| "second".into()),
                    )),
            )
    }
}

/// The first total survives while a second total that would clip has no prepaint bounds.
#[gpui::test]
fn whole_figures_at_both_scales(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    for scale in [1., 2.] {
        for width in [220., 269., 270., 400., 600.] {
            let mut view = crate::test_scale::draw_at(cx, (width, 181.), scale, Probe);
            let first = crate::test_scale::bounds_of(&mut view, "first".into());
            assert!(first.right() <= px(width));
            if let Some(second) = view.debug_bounds("second") {
                assert!(second.right() <= px(width));
            } else {
                assert!(width < 270.);
            }
            let table = crate::test_scale::bounds_of(&mut view, "whole-table".into());
            view.update(|_, cx| {
                let header = crate::design::table_head_h(cx);
                let row = crate::design::table_row_h(cx);
                let lines = (f32::from(table.size.height) - header) / row;
                assert!((lines - lines.round()).abs() < 0.01);
            });
        }
    }
}

/// Repainting between touchpad events must not discard a fraction of a row.
struct ScrollProbe(moon_ui::MoonVirtualListScrollHandle);

impl Render for ScrollProbe {
    /// Use the real table's row and header metrics so its maximum is also under test.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let table = MoonDataTable::new("scroll-table", 100, |_, _, _| MoonDataRow::new([]))
            .row_height(crate::design::table_row_h(cx))
            .header_height(crate::design::table_head_h(cx));
        moon_ui::v_flex().size_full().child(host(
            "scroll-host",
            false,
            "",
            MoonPalette::active(cx),
            cx,
            &crate::panels::common::tests::instance("Orders~ab12"),
            table.track_scroll(&self.0),
        ))
    }
}

/// Small moves accumulate, a full wheel step survives and the last row fits exactly.
#[gpui::test]
fn tablefix_scroll_preserves_motion_until_the_end(cx: &mut gpui::TestAppContext) {
    crate::test_locale::warm();
    cx.update(moon_ui::init);
    let handle = moon_ui::MoonVirtualListScrollHandle::new();
    let mut view = crate::test_scale::draw_at(cx, (360., 187.), 1., ScrollProbe(handle.clone()));
    let scroll = handle.0.borrow().base_handle.clone();
    let row = view.update(|_, cx| crate::design::table_row_h(cx));
    let mut moved = 0.;
    for delta in [3., 4., 5., 6., 7., 8., 3., 8., row * 3.] {
        moved += delta;
        scroll.set_offset(gpui::point(px(0.), scroll.offset().y - px(delta)));
        view.update(|w, cx| {
            let _ = w.draw(cx);
        });
        assert_eq!(scroll.offset().y, px(-moved));
    }
    let end = scroll.max_offset().y;
    assert!(end > px(moved));
    scroll.set_offset(gpui::point(px(0.), -end));
    view.update(|w, cx| {
        let _ = w.draw(cx);
    });
    assert_eq!(scroll.offset().y, -end);
    assert_eq!(f32::from(end) % row, 0.);
}
