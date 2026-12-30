//! An order button must identify both direction and target at the allocator floor.

use super::*;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, div, px, size,
};
use moon_core::config::{Language, UiThemeMode, presets::library::ButtonIcon};

/// The inspector uses the live face without a target. Give it a real resolved activation.
struct Sample {
    button: Button,
    state: ButtonState,
    width: f32,
    height: f32,
}

impl Render for Sample {
    /// An independent mask exposes overflow without relying on the dock's available width.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(self.width))
            .h(px(self.height))
            .overflow_hidden()
            .debug_selector(|| "sample-slot".into())
            .child(crate::panels::own_button_block::face(
                "sample-face".into(),
                &self.button,
                self.state.clone(),
                None,
                cx,
            ))
    }
}

/// A split temporarily below the allocator floor needs a visible reason for disabling input.
#[test]
fn collapsed_button_tooltip_explains_how_to_enable_it() {
    terminal(
        concat!(
            module_path!(),
            "::collapsed_button_tooltip_explains_how_to_enable_it"
        ),
        |t| {
            let button = button(K::OrderSize(2));
            let state = face(t, &button);
            assert!(state.enabled());
            let sample = Sample {
                button,
                state,
                width: 65.,
                height: 24.,
            };
            let handle = t.cx.open_window(size(px(520.), px(240.)), |_, _| sample);
            let mut v = VisualTestContext::from_window(handle.into(), &t.cx);
            v.simulate_frame();
            let at = v
                .debug_bounds("own-button-disabled")
                .expect("collapsed button")
                .center();
            v.simulate_mouse_move(at, None, Modifiers::none());
            v.simulate_frame();
            t.cx.executor()
                .advance_clock(std::time::Duration::from_millis(900));
            v.simulate_frame();
            assert!(
                v.debug_bounds(
                    "value-tooltip:Size B3 · group. Enlarge the block to use this button."
                )
                .is_some()
            );
            handle
                .update(&mut t.cx, |view, _, cx| {
                    view.width = 170.;
                    view.height = 52.;
                    cx.notify();
                })
                .unwrap();
            v.simulate_frame();
            assert!(v.debug_bounds("own-button-disabled").is_none());
            assert!(v.debug_bounds("value-tooltip:Size B3 · group").is_some());
        },
    );
}

/// The full direction fits even with an optional icon. A long core still has its own row.
#[test]
fn minimum_button_keeps_the_order_direction_and_reach_separate() {
    terminal(
        concat!(
            module_path!(),
            "::minimum_button_keeps_the_order_direction_and_reach_separate"
        ),
        |t| {
            let sample = |t: &Terminal, key, width, height| {
                let button = Button {
                    icon: Some(ButtonIcon::ArrowUp),
                    ..button(key)
                };
                let state = face(t, &button);
                assert!(state.enabled(), "{state:?}");
                Sample {
                    button,
                    state,
                    width,
                    height,
                }
            };
            let initial = sample(t, K::NewLong, 90., 36.);
            let window = t.cx.open_window(size(px(520.), px(240.)), |_, _| initial);
            let mut v = VisualTestContext::from_window(window.into(), &t.cx);
            for (theme, zoom) in [(UiThemeMode::Light, 2.), (UiThemeMode::Dark, 1.)] {
                v.update(|w, c| {
                    moon_ui::MoonTheme::install_config(
                        crate::startup::moon_theme_config_for_presentation(theme, zoom),
                        c,
                    );
                    w.set_content_zoom(zoom, c);
                });
                for language in Language::ALL {
                    // The terminal fixture holds and restores the locale guard.
                    rust_i18n::set_locale(language.code());
                    for (key, width, height) in [
                        (K::NewLong, 90., 36.),
                        (K::NewShort, 90., 36.),
                        (K::NewShort, 170., 52.),
                    ] {
                        let mut next = sample(t, key, width, height);
                        if width > 100. {
                            next.state.reach = "CORE_LONG_TARGET_0123456789".into();
                        }
                        let label = next.state.caption.clone();
                        window
                            .update(&mut t.cx, |view, _, cx| {
                                *view = next;
                                cx.notify();
                            })
                            .unwrap();
                        v.simulate_frame();
                        let slot = v.debug_bounds("sample-slot").unwrap();
                        let caption = v.debug_bounds("own-button-caption").unwrap();
                        let reach = v.debug_bounds("own-button-reach").unwrap();
                        for row in [caption, reach] {
                            assert!(
                                !row.is_empty() && slot.intersect(&row) == row,
                                "{row:?} in {slot:?}"
                            );
                        }
                        assert!(
                            caption.bottom() <= reach.top(),
                            "{key:?} {caption:?} {reach:?}"
                        );
                        v.update(|_, cx| {
                            let needed =
                                crate::design::ui_text_width_zoomed(cx, &label, 13., 600., false);
                            assert!(
                                caption.size.width.as_f32() + 1. >= needed,
                                "{label}: {caption:?}, {needed}"
                            );
                            assert!(
                                reach.size.width.as_f32() + 1.
                                    >= crate::design::mono_caption_text_width(cx, "XALPHA", 500.)
                            );
                        });
                    }
                }
            }
        },
    );
}
