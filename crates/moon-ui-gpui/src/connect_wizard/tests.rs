//! Where the wizard opens, against work areas it does and does not fit in, and how large its links are.

use gpui::{
    Bounds, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, Render,
    Styled, Window, div, point, px, size,
};
use moon_core::config::UiThemeMode;
use moon_ui::{MoonTheme, h_flex};

use super::{DEFAULT_SIZE, MIN_SIZE, opening_bounds};
use crate::design;

/// A work area with its top-left corner at `(x, y)`.
fn work_area(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds {
        origin: point(px(x), px(y)),
        size: size(px(w), px(h)),
    }
}

/// Whether `inner` lies wholly inside `outer`.
fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    inner.origin.x >= outer.origin.x
        && inner.origin.y >= outer.origin.y
        && inner.right() <= outer.right()
        && inner.bottom() <= outer.bottom()
}

/// A work area the default fits in leaves the size alone and centres the window in it, on a
/// second monitor as well as on the first; an unknown display leaves the size alone too.
#[test]
fn a_roomy_or_unknown_display_keeps_the_default_size() {
    let default = size(px(DEFAULT_SIZE.0), px(DEFAULT_SIZE.1));
    // A second monitor to the right of the first: its work area does not start at the origin.
    let second = work_area(2560.0, 0.0, 2560.0, 1392.0);
    let opened = opening_bounds(Some(second), 1.0);
    assert_eq!(opened.size, default);
    assert_eq!(opened.center(), second.center());

    assert_eq!(opening_bounds(None, 1.0).size, default);
}

/// On a 1366×768 laptop the taskbar leaves 720 px: the default height centred on the whole
/// screen would open the footer's buttons under it, and a zoomed interface would not fit the
/// width either. The window is held to the work area and stays inside it.
#[test]
fn a_small_display_holds_the_window_inside_its_work_area() {
    let laptop = work_area(0.0, 0.0, 1366.0, 720.0);

    let opened = opening_bounds(Some(laptop), 1.0);
    assert_eq!(opened.size.width, px(DEFAULT_SIZE.0));
    assert_eq!(opened.size.height, laptop.size.height);
    assert!(inside(opened, laptop), "{opened:?}");

    let zoomed = opening_bounds(Some(laptop), 1.5);
    assert_eq!(zoomed.size.width, px(DEFAULT_SIZE.0 * 1.5));
    assert_eq!(zoomed.size.height, laptop.size.height);
    assert!(inside(zoomed, laptop), "{zoomed:?}");

    // A taskbar on the left edge moves the work area, and the window with it.
    let side_taskbar = work_area(62.0, 0.0, 1304.0, 768.0);
    assert!(inside(
        opening_bounds(Some(side_taskbar), 1.5),
        side_taskbar
    ));
}

/// A work area smaller than the minimum cannot push the window under the size its layout is made
/// for: the minimum wins and the window overhangs instead.
#[test]
fn the_minimum_size_outranks_a_tiny_display() {
    let opened = opening_bounds(Some(work_area(0.0, 0.0, 320.0, 240.0)), 1.0);
    assert_eq!(opened.size, size(px(MIN_SIZE.0), px(MIN_SIZE.1)));
}

const LINK: &str = "Paste the key";

/// A link beside nothing else, and the same words as the line it stands in would draw them.
struct LinkProbe;

impl Render for LinkProbe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let words = div()
            .debug_selector(|| "words".into())
            .font_family(design::ui_font())
            .font_weight(FontWeight::MEDIUM)
            .text_size(design::t_body(cx))
            .child(LINK);
        let link = div()
            .debug_selector(|| "link".into())
            .child(super::render::link("probe", LINK, cx));
        div()
            .child(h_flex().child(words))
            .child(h_flex().child(link))
    }
}

/// Regression target: a link larger than its line or in another face, at any text size.
#[gpui::test]
fn a_link_is_as_wide_as_the_same_words_in_its_line(cx: &mut gpui::TestAppContext) {
    for zoom in [0.8, 1.0, 1.5] {
        cx.update(|app| {
            let theme = UiThemeMode::Dark;
            let config = crate::startup::moon_theme_config_for_presentation(theme, zoom);
            MoonTheme::install_config(config, app);
        });
        let handle = cx.open_window(size(px(600.0), px(200.0)), |_, _| LinkProbe);
        let mut visual = gpui::VisualTestContext::from_window(handle.into(), cx);
        for _ in 0..3 {
            visual.update(|window, app| {
                let _ = window.draw(app);
            });
        }
        let width = |visual: &mut gpui::VisualTestContext, selector: &'static str| {
            f32::from(visual.debug_bounds(selector).expect(selector).size.width)
        };
        let (words, link) = (width(&mut visual, "words"), width(&mut visual, "link"));
        assert!((words - link).abs() <= 1.0, "{zoom}: {words} and {link}");
    }
}
