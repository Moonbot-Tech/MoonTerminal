//! Drive the real tooltip and popup widgets through a stamped headless Root.

use super::*;
use crate::panels::ReportPanel;
use gpui::{
    AnyWindowHandle, InteractiveElement, MouseDownEvent, MouseUpEvent, PlatformInput,
    StatefulInteractiveElement, point,
};
use moon_ui::{MoonButton, MoonDropdown, MoonMenuItem};
use std::time::Duration;

/// Position every trigger at the origin so clicks never depend on translated widths.
enum Trigger {
    Figure,
    Coins,
    Native,
    Button,
    Dropdown(bool),
    Report(gpui::Entity<ReportPanel>),
}

impl Render for Trigger {
    /// Use the same last-child marker as the Shell.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self {
            Self::Figure => {
                use crate::chartdx::auto_figures_sync::RowTitle;
                use crate::panels::chart::line_card::{CardLine, line_card};
                let line = CardLine {
                    title: &RowTitle::Named("PRIVATE_A".into()),
                    tag: None,
                    tf: moon_core::config::auto_figures::TfId::H1,
                    touches: 3,
                    born_ms: 0.,
                    events: Default::default(),
                };
                line_card(&line, 1000., moon_ui::MoonPalette::active(cx), cx)
            }
            Self::Coins => crate::controls::coin_search::render_popup(
                "report-coins",
                crate::controls::coin_search::CoinResults::Query(Vec::new()),
                &HashSet::new(),
                &HashSet::new(),
                false,
                Some(1),
                Some("CORE_A".into()),
                None,
                moon_ui::MoonPalette::active(cx),
                cx,
                |_, _, _, _| {},
                |_, _, _| {},
                |_, _| {},
                |_, _| {},
            )
            .into_any_element(),
            Self::Native => div()
                .id("native")
                .w(px(100.))
                .h(px(32.))
                .tooltip(crate::panels::common::text_tooltip("TIP_A"))
                .into_any_element(),
            Self::Button => MoonButton::new("managed")
                .label("UNIT_01")
                .tooltip("TIP_B")
                .render()
                .into_any_element(),
            Self::Dropdown(open) => MoonDropdown::new("dropdown")
                .label("UNIT_01")
                .item(MoonMenuItem::new("CORE_A"))
                .open(*open)
                .into_any_element(),
            Self::Report(view) => view.update(cx, |panel, cx| panel.strategy_fixture(cx)),
        };
        div()
            .size_full()
            .child(content)
            .children(map::stamp(window, None))
    }
}

/// A real Root owns the same private tooltip overlay as the product.
fn open(
    app: &mut HeadlessAppContext,
    build: impl FnOnce(&mut Window, &mut App) -> Trigger,
) -> AnyWindowHandle {
    app.open_window(size(px(620.), px(400.)), |window, cx| {
        let trigger = build(window, cx);
        let view = cx.new(|_| trigger);
        cx.new(|cx| crate::window::windowing::frame(Root::new(view, window, cx).bordered(false)))
    })
    .expect("open layer fixture")
    .into()
}

/// Finish a capture between draws so queued notifications can invalidate its stamp.
fn capture(app: &mut HeadlessAppContext, handle: AnyWindowHandle) -> Result<CoverMap, Refusal> {
    let capture = app
        .update_window(handle, |_, window, cx| {
            let capture = arm(window, cx).expect("arm");
            let _ = window.draw(cx);
            window.render_to_image().expect("armed scene");
            capture
        })
        .expect("draw");
    app.update_window(handle, |_, window, cx| capture.take_union(window, cx))
        .expect("union")
}

/// A custom line title is private even when the chart's permanent row labels are off.
#[test]
fn named_figure_hover_refuses_the_picture() {
    fixtures::on_visual_stack(|| {
        crate::test_locale::warm();
        let (mut app, glyphs) = recorder(1.);
        let handle = open(&mut app, |_, _| Trigger::Figure);
        assert_eq!(
            capture(&mut app, handle).unwrap_err(),
            Refusal::UnwrappedLayer
        );
        assert!(glyphs.borrow().iter().any(|g| g.text.contains("PRIVATE_A")));
    });
}

/// A sole-core heading sits outside the root's menu registry. Its inline layer must refuse.
#[test]
fn inline_coin_results_refuse_even_without_hits() {
    fixtures::on_visual_stack(|| {
        crate::test_locale::warm();
        let (mut app, glyphs) = recorder(1.);
        let handle = open(&mut app, |_, _| Trigger::Coins);
        assert_eq!(
            capture(&mut app, handle).unwrap_err(),
            Refusal::UnwrappedLayer
        );
        assert!(glyphs.borrow().iter().any(|g| g.text.contains("CORE_A")));
    });
}

/// Check the actual ink before and during capture, including restoration of the native tip.
#[test]
fn suppresses_both_visible_tooltips_only_for_the_picture() {
    fixtures::on_visual_stack(|| {
        crate::test_locale::warm();
        for (trigger, token) in [(Trigger::Native, "TIP_A"), (Trigger::Button, "TIP_B")] {
            let (mut app, glyphs) = recorder(1.);
            let handle = open(&mut app, |_, _| trigger);
            app.update_window(handle, |_, window, cx| {
                window.simulate_mouse_move(point(px(10.), px(10.)), cx);
            })
            .unwrap();
            app.run_until_parked();
            for millis in [600, 200] {
                app.advance_clock(Duration::from_millis(millis));
                app.run_until_parked();
            }
            let visible = || glyphs.borrow().iter().any(|g| g.text.contains(token));
            app.capture_screenshot(handle).unwrap();
            assert!(visible(), "missing visible {token}");
            capture(&mut app, handle).expect("tooltip suppressed");
            assert!(!visible(), "{token} in stamped frame");
            if token == "TIP_A" {
                app.capture_screenshot(handle).unwrap();
                assert!(visible(), "GPUI hover lost");
            }
        }
    });
}

/// A dropdown in another window must neither block the shot nor be dismissed by it.
#[test]
fn dropdown_refusal_is_scoped_to_its_window() {
    fixtures::on_visual_stack(|| {
        crate::test_locale::warm();
        let (mut app, _) = recorder(1.);
        let first = open(&mut app, |_, _| Trigger::Dropdown(false));
        let other = open(&mut app, |_, _| Trigger::Dropdown(true));
        capture(&mut app, first).expect("closed dropdown");
        assert_eq!(
            capture(&mut app, other).unwrap_err(),
            Refusal::UnwrappedLayer
        );
    });
}

/// A pending show must cancel the capture even if the native worker already read a stamp.
#[test]
fn a_new_button_tooltip_invalidates_an_earlier_stamp() {
    fixtures::on_visual_stack(|| {
        crate::test_locale::warm();
        let (mut app, glyphs) = recorder(1.);
        let handle = open(&mut app, |_, _| Trigger::Button);
        let request = app
            .update_window(handle, |_, window, cx| {
                let request = arm(window, cx).unwrap();
                let _ = window.draw(cx);
                assert!(!request.numbers.is_empty());
                window.simulate_mouse_move(point(px(10.), px(10.)), cx);
                request
            })
            .unwrap();
        app.run_until_parked();
        for millis in [600, 200] {
            app.advance_clock(Duration::from_millis(millis));
            app.run_until_parked();
        }
        app.capture_screenshot(handle).unwrap();
        assert!(glyphs.borrow().iter().any(|g| g.text.contains("TIP_B")));
        let result = app
            .update_window(handle, |_, window, cx| request.take_union(window, cx))
            .unwrap();
        assert_eq!(result.unwrap_err(), Refusal::UnwrappedLayer);
    });
}

/// The strategy picker owns a separate popup, invisible to the PopoverState observers.
#[test]
fn open_report_strategy_list_refuses_the_picture() {
    fixtures::in_own_data_dir(
        concat!(
            module_path!(),
            "::open_report_strategy_list_refuses_the_picture"
        ),
        || {
            fixtures::on_visual_stack(|| {
                crate::test_locale::warm();
                let (mut app, _) = recorder(1.);
                let handle = open(&mut app, |window, cx| {
                    let backend = super::super::tests::dock_backend(false, cx);
                    Trigger::Report(
                        cx.new(|cx| ReportPanel::new(backend, "UNIT_01".into(), window, cx)),
                    )
                });
                capture(&mut app, handle).expect("closed combobox");
                app.update_window(handle, |_, window, cx| {
                    let position = point(px(10.), px(10.));
                    window.simulate_mouse_move(position, cx);
                    window.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            position,
                            click_count: 1,
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            position,
                            click_count: 1,
                            ..Default::default()
                        }),
                        cx,
                    );
                })
                .unwrap();
                assert_eq!(
                    capture(&mut app, handle).unwrap_err(),
                    Refusal::UnwrappedLayer
                );
            });
        },
    );
}
