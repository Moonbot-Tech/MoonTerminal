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

/// A normal work area gets a proportional window, including on a monitor left of Main.
#[test]
fn wizard_window_scales_with_the_visible_desktop() {
    let work = work_area(-1440.0, 40.0, 1440.0, 960.0);
    let opened = opening_bounds(Some(work), 1.0);
    assert_eq!(opened.size, size(px(1080.0), px(720.0)));
    assert_eq!(opened.center(), work.center());
}

/// A large desktop caps the form, while an unknown display keeps the design fallback.
#[test]
fn wizard_window_caps_a_large_display_and_keeps_the_unknown_display_fallback() {
    let second = work_area(2560.0, 0.0, 2560.0, 1392.0);
    let opened = opening_bounds(Some(second), 1.0);
    assert_eq!(opened.size, size(px(1200.0), px(960.0)));
    assert_eq!(opened.center(), second.center());
    assert_eq!(
        opening_bounds(None, 1.0).size,
        size(px(DEFAULT_SIZE.0), px(DEFAULT_SIZE.1))
    );
}

/// Content zoom raises the minimum without scaling the desktop or covering the taskbar.
#[test]
fn wizard_window_respects_zoom_and_taskbar_insets() {
    let laptop = work_area(0.0, 0.0, 1366.0, 720.0);
    let opened = opening_bounds(Some(laptop), 1.0);
    assert_eq!(opened.size, size(px(1025.0), px(540.0)));
    assert!(inside(opened, laptop), "{opened:?}");

    let zoomed = opening_bounds(Some(laptop), 1.5);
    assert_eq!(zoomed.size, size(px(1025.0), px(MIN_SIZE.1 * 1.5)));
    assert!(inside(zoomed, laptop), "{zoomed:?}");

    let side_taskbar = work_area(62.0, 0.0, 1304.0, 768.0);
    let opened = opening_bounds(Some(side_taskbar), 1.5);
    assert!(inside(opened, side_taskbar));
    assert_eq!(opened.center(), side_taskbar.center());
}

/// A tiny desktop still needs the wizard's title bar and footer to remain reachable.
#[test]
fn wizard_window_fits_even_when_the_minimum_exceeds_the_display() {
    let tiny = work_area(0.0, 0.0, 320.0, 240.0);
    assert_eq!(opening_bounds(Some(tiny), 1.0), tiny);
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
