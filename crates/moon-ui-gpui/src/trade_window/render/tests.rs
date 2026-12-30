//! Headless layout coverage of the production trade-detail titlebar.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AppContext, Bounds, Context, IntoElement, ParentElement, Pixels, Render, Styled, Window, div,
    px,
};
use moon_core::config::UiThemeMode;
use moon_ui::{MoonButtonSegment, MoonDropdown, MoonPalette, MoonSize};

use super::{focus_button, trade_header};

/// The axis always occupies 16 monitor-logical pixels. The six-pixel gap belongs to the
/// interface, so only that gap should grow when the window content is magnified.
#[gpui::test]
fn workspace_look_trade_caption_clears_the_axis_at_every_zoom(cx: &mut gpui::TestAppContext) {
    cx.update(moon_ui::init);
    let view = cx.add_empty_window();
    for zoom in [0.75, 1., 2.] {
        view.update(|window, cx| {
            window.set_content_zoom(zoom, cx);
            assert_eq!(window.content_zoom(), zoom);
            let sf = window.scale_factor();
            let bottom = f32::from(super::caption_bottom(window, cx));
            let clearance = bottom * sf - 16. * (sf / zoom);
            assert!(
                (clearance - 6. * sf).abs() < 0.001,
                "zoom {zoom}, bottom {bottom}"
            );
        });
    }
}

/// The report glyph must resolve through the same asset source as MoonButton's other icons.
#[test]
fn report_action_resolves_its_own_symbol() {
    use crate::problem_report::{REPORT_ICON, TerminalAssets};
    use gpui::AssetSource;
    let icon = TerminalAssets.load(REPORT_ICON).unwrap().unwrap();
    assert!(icon.starts_with(b"<svg"));
    assert!(
        TerminalAssets
            .list("icons/")
            .unwrap()
            .iter()
            .any(|path| path.as_ref() == REPORT_ICON)
    );
}

/// Supply inert settings/scale triggers to the real header, without a backend or trade fetch.
struct HeaderHarness {
    width: f32,
    boxes: Rc<RefCell<Vec<Bounds<Pixels>>>>,
}

impl Render for HeaderHarness {
    /// Lay out the real header with a long title and the shared icon settings trigger.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let boxes = self.boxes.clone();
        let settings = crate::panels::common::popup_gear_trigger_dense(
            "header-settings",
            rust_i18n::t!("trade_window.settings.tip").to_string(),
            false,
        )
        .into_any_element();
        // The scale slot is the same MoonUI trigger size and width as controls::scale; handlers
        // and menu contents do not participate in the closed titlebar's layout.
        let p = MoonPalette::active(cx);
        let scale = MoonDropdown::new("header-scale")
            .trigger_width_scaled(58.0)
            .trigger_size(MoonSize::Xs.into())
            .segment(MoonButtonSegment::new("\u{1f50d}").color(p.text_muted))
            .segment(MoonButtonSegment::new(
                rust_i18n::t!("toolbar.scale_auto_short").to_string(),
            ))
            .into_any_element();
        div().w(px(self.width)).child(
            trade_header(
                "UNIT_TRADE_LONG_NAME ".repeat(20),
                false,
                focus_button(None).render().into_any_element(),
                settings,
                scale,
                cx,
            )
            .on_children_prepainted(move |bounds, _, _| *boxes.borrow_mut() = bounds),
        )
    }
}

/// A missing key or placeholder would lose either the source of the held prints or the venue.
#[test]
fn missing_lead_names_the_venue_in_every_locale() {
    let mut captions = std::collections::HashSet::new();
    for locale in ["ru", "en", "es", "uk", "tr", "pt", "vi", "zh"] {
        let _locale = crate::test_locale::force(locale);
        let text = super::lead_caption("CORE_A", "EX-XX");
        assert!(text.starts_with("CORE_A") && text.contains("EX-XX"));
        assert!(
            captions.insert(text),
            "{locale} fell back to another locale"
        );
    }
}

/// Removing title truncation or fixed control sizing clips/overlaps buttons at minimum width.
/// Exercise all locales and themes, including the 360-content-pixel width at 200% UI zoom.
#[gpui::test]
fn trade_header_controls_fit_every_locale(cx: &mut gpui::TestAppContext) {
    cx.update(moon_ui::init);
    for locale in ["ru", "en", "es", "uk", "tr", "pt", "vi", "zh"] {
        let _locale = crate::test_locale::force(locale);
        for mode in [
            UiThemeMode::Dark,
            UiThemeMode::Light,
            UiThemeMode::Graphite,
            UiThemeMode::Obsidian,
            UiThemeMode::LightExperimental,
            UiThemeMode::DarkExperimental,
        ] {
            cx.update(|cx| {
                moon_ui::MoonTheme::install_config(
                    crate::startup::moon_theme_config_for_presentation(mode, 1.0),
                    cx,
                )
            });
            for width in [360.0, 720.0, 1920.0] {
                let boxes = Rc::new(RefCell::new(Vec::new()));
                let sink = boxes.clone();
                let handle = cx.add_window(move |_, _| HeaderHarness { width, boxes: sink });
                cx.update_window(handle.into(), |_, window, cx| {
                    window.draw(cx).clear();
                })
                .unwrap();
                let mut boxes = boxes.borrow().clone();
                // Under the Facet skin the header's bottom border is a fading rule: one more
                // child, out of flow, added after the row's own. It must lie along the row's
                // bottom edge at full width — a rule that collapsed or drifted off that edge
                // would leave the title bar open over the chart, and only under Obsidian.
                if cx.update(|cx| crate::design::is_facet(cx)) {
                    let rule = boxes
                        .pop()
                        .expect("the Facet header carries its bottom rule");
                    let near = |a: Pixels, b: Pixels| (a - b).abs() <= px(0.5);
                    assert!(
                        near(rule.origin.x, px(0.0)) && near(rule.size.width, px(width)),
                        "{locale}: the rule must span the header at width {width}: {rule:?}"
                    );
                    // The title fills the row's height, so its bottom is where the border row —
                    // the one pixel the rule stands in for — begins.
                    assert!(
                        near(rule.size.height, px(1.0)) && near(rule.origin.y, boxes[0].bottom()),
                        "{locale}: the rule must be the header's last pixel row: {rule:?}"
                    );
                }
                let custom_controls = crate::design::show_custom_window_controls();
                assert_eq!(boxes.len(), if custom_controls { 6 } else { 5 });
                for bounds in boxes.iter() {
                    assert!(
                        bounds.origin.x >= px(0.0) && bounds.right() <= px(width + 0.5),
                        "{locale}: child clipped at width {width}: {bounds:?}"
                    );
                }
                for pair in boxes.windows(2) {
                    assert!(
                        pair[0].right() <= pair[1].origin.x,
                        "{locale}: titlebar children overlap at width {width}"
                    );
                }
                assert!(boxes[0].size.width > px(0.0), "title must remain readable");
                // Three 25px native controls with two 2px gaps, independently specified by
                // MoonUI's frame contract; dropping maximize or shrinking the group fails.
                if custom_controls {
                    assert_eq!(boxes[5].size.width, px(79.0));
                }
                cx.update_window(handle.into(), |_, window, _| window.remove_window())
                    .unwrap();
            }
        }
    }
}
