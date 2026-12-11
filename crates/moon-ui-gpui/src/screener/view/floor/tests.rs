//! The Screener floor against the controls it reserves room for, as the real components draw them.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, TestAppContext, VisualTestContext, Window, div, px, size,
};
use moon_core::config::UiThemeMode;
use moon_ui::{MoonButton, MoonButtonSize, MoonButtonVariant, MoonTheme};

use super::super::scan::calculate_label;
use super::super::{filters_captions, filters_dropdown, filters_trigger_w};
use super::{bottom_bar_width, calculate_width};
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

/// Catches a floor that reserves less than the idle Calculate button draws at — a caption grown
/// in a language, or a button padding MoonUI widened — which would clip the button at the floor.
#[gpui::test]
fn calculate_reserve_covers_the_drawn_button(cx: &mut TestAppContext) {
    install_theme(cx);
    for locale in LOCALES {
        let _locale = crate::test_locale::force(locale);
        let reserved = cx.update(|cx| calculate_width(cx, MoonButtonSize::density(cx)));
        let label = calculate_label(None);
        let drawn = drawn_width(cx, move |cx| {
            MoonButton::new("floor-calculate")
                .label(label.clone())
                .size(MoonButtonSize::density(cx))
                .variant(MoonButtonVariant::Soft)
                .render()
                .into_any_element()
        });
        assert!(
            drawn <= reserved + 0.5,
            "{locale}: Calculate draws {drawn} px, the floor reserves {reserved}"
        );
    }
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

/// Catches the floor creeping back up to where it stood before #1423 — the old 900 px that Assets
/// uses — in any language at the default font: a control added to the bar, a caption grown in a
/// translation, or a yielding part (the count, a running Calculate) reserved again would keep the
/// Screener as wide as before beside a chart.
#[gpui::test]
fn floor_is_narrower_than_the_old_fixed_one(cx: &mut TestAppContext) {
    install_theme(cx);
    for locale in LOCALES {
        let _locale = crate::test_locale::force(locale);
        let width = cx.update(|cx| bottom_bar_width(cx));
        assert!(width < 900.0, "{locale}: the bar needs {width} px");
    }
}
