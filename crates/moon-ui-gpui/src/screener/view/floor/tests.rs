//! The Screener floor against the controls it reserves room for, as the real components draw them.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, TestAppContext, VisualTestContext, Window, div, px, size,
};
use moon_core::config::UiThemeMode;
use moon_ui::{MoonButtonSize, MoonTheme};

use super::super::{
    bar_switch, bar_switch_w, filters_captions, filters_dropdown, filters_trigger_w,
    switch_captions,
};
use super::min_window_size;
use crate::controls::trigger_fit;

/// Every interface language the terminal ships.
const LOCALES: [&str; 8] = ["ru", "en", "es", "uk", "tr", "pt", "vi", "zh"];

/// One control drawn alone, wrapped so its laid-out width can be read back.
struct Probe {
    build: Box<dyn Fn(&mut Context<Self>) -> AnyElement>,
}

impl Render for Probe {
    /// Draw the control at its own width, in a row far wider than it needs.
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().w_full().flex().child(
            div()
                .flex_none()
                .debug_selector(|| "floor-probe".into())
                .child((self.build)(cx)),
        )
    }
}

/// Install the terminal's theme as the app opens it, at the default Font slider.
fn install_theme(cx: &mut TestAppContext) {
    cx.update(|cx| {
        MoonTheme::install_config(
            crate::startup::moon_theme_config_for_presentation(UiThemeMode::Light, 1.0),
            cx,
        );
    });
}

/// Laid-out width of the control `build` returns, in pixels.
fn drawn_width(
    cx: &mut TestAppContext,
    build: impl Fn(&mut Context<Probe>) -> AnyElement + 'static,
) -> f32 {
    let window = cx.open_window(size(px(2000.0), px(200.0)), move |_, _| Probe {
        build: Box::new(build),
    });
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    for _ in 0..3 {
        visual.update(|window, _| window.refresh());
        visual.run_until_parked();
    }
    visual
        .debug_bounds("floor-probe")
        .expect("the probe is drawn")
        .size
        .width
        .as_f32()
}

/// Catches the floor measuring the Filters button differently from `filters_dropdown`, the
/// builder that draws it: the floor would then clip the button or leave a gap it never fills.
#[gpui::test]
fn the_filters_button_reserves_what_it_draws(cx: &mut TestAppContext) {
    install_theme(cx);
    for locale in LOCALES {
        let _locale = crate::test_locale::force(locale);
        let reserved = cx.update(|cx| {
            filters_trigger_w(cx) * trigger_fit::design_scale(cx, MoonButtonSize::density(cx))
        });
        for caption in filters_captions() {
            let drawn = drawn_width(cx, move |cx| {
                filters_dropdown(&caption, cx).into_any_element()
            });
            assert!(
                (drawn - reserved).abs() <= 0.5,
                "{locale}: the Filters button draws {drawn} px, the floor reserves {reserved}"
            );
        }
    }
}

/// Catches the floor measuring a switch differently from what draws: its caption in another font or size
/// than the component's would clip the column menu right of it.
#[gpui::test]
fn the_switches_reserve_what_they_draw(cx: &mut TestAppContext) {
    install_theme(cx);
    for locale in LOCALES {
        let _locale = crate::test_locale::force(locale);
        for caption in switch_captions().map(Some).into_iter().chain([None]) {
            let reserved = cx.update(|cx| bar_switch_w(caption.as_deref(), cx));
            let shown = caption.clone();
            let drawn = drawn_width(cx, move |_| {
                bar_switch("probe-switch", shown.clone()).into_any_element()
            });
            assert!(
                (drawn - reserved).abs() <= 1.0,
                "{locale}: {caption:?} draws {drawn} px, the floor reserves {reserved}"
            );
        }
    }
}

/// Catches the floor creeping back up, in any language at the default font: a control added to the
/// bar, a caption grown in a translation, or a yielding part (the count) reserved again would make
/// the Screener wider beside a chart (#1423).
#[gpui::test]
fn the_window_goes_narrow_beside_a_chart(cx: &mut TestAppContext) {
    install_theme(cx);
    for locale in LOCALES {
        let _locale = crate::test_locale::force(locale);
        let width = cx.update(|cx| min_window_size(cx)).width;
        assert!(width <= px(660.0), "{locale}: the window needs {width:?}");
    }
}
